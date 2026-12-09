//! 深海: the window sinks under the sea. Light from the surface ripples over
//! everything and falls in slow shafts; marine snow drifts down; kelp sways
//! from the floor and bends away from the pointer; jellyfish pulse along,
//! trailing their tentacles; a school of fish wheels about and scatters from
//! the pointer. Bubbles rise and get caught under the panels, gathering into
//! air pockets that slide to the edge and spill round it (the pointer pokes
//! them loose). The dark water lights up where the pointer passes, and a
//! hermit crab potters along the tops of the panels, hiding in its shell
//! when the pointer comes close. The agent drives it: a running turn sets
//! the school circling over the composer and bubbles streaming from it, a
//! tool call puffs bubbles and sets the crab snipping, a finished turn sends
//! a whale gliding through the deep and a wave of light across the water, a
//! failed one clouds the water with ink and scatters the fish.
//!
//! - `caustics`: the rippling light texture.
//! - `paint`: drawing a frame.

mod caustics;
mod paint;

use std::{f32::consts::TAU, sync::Arc, time::Instant};

use gpui::{Bounds, Hsla, Pixels, RenderImage, Styled, Window};

use crate::ambience::{Ground, Rng, Surface, View};
use caustics::Caustics;

const fn tint(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

const PLANKTON: Hsla = tint(0.48, 1., 0.66, 1.);

/// The backdrop veil, top and bottom: sunlit teal down to the deep.
pub(crate) const VEIL: (u32, u32) = (0x0c3b55, 0x05182a);

/// Deep-water glass: teal shading to navy, lit along the top.
pub(crate) fn glass<E: Styled>(element: E, corners: [f32; 4], strong: bool) -> E {
    let (top, bottom) = if strong { (0.6, 0.62) } else { (0.44, 0.48) };
    let shadow = |color: Hsla, y: f32, blur: f32, inset: bool| gpui::BoxShadow {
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
            gpui::linear_color_stop(tint(0.53, 0.55, 0.22, top), 0.),
            gpui::linear_color_stop(tint(0.6, 0.6, 0.1, bottom), 1.),
        ))
        .shadow(vec![
            shadow(tint(0.6, 0.7, 0.04, 0.45), 16., 34., false),
            shadow(tint(0.6, 0.7, 0.04, 0.25), 3., 8., false),
            shadow(tint(0.5, 0.8, 0.8, 0.28), 1.2, 0., true),
            shadow(tint(0.5, 0.9, 0.5, 0.1), -12., 22., true),
        ])
}

pub(crate) fn edge(focused: bool) -> Hsla {
    if focused { tint(0.48, 0.85, 0.62, 0.9) } else { tint(0.5, 0.7, 0.8, 0.16) }
}

struct Snow {
    x: f32,
    y: f32,
    r: f32,
    alpha: f32,
    fall: f32,
    phase: f32,
}

struct Jelly {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    phase: f32,
    rate: f32,
    hue: f32,
    near: bool,
    /// Brighter where the pointer stirs it.
    glow: f32,
    tentacles: Vec<Vec<(f32, f32)>>,
}

impl Jelly {
    /// How far the bell is squeezed, 0 to 1.
    fn squeeze(&self, t: f32) -> f32 {
        (t * self.rate + self.phase).sin().max(0.).powi(2)
    }
}

struct Fish {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    phase: f32,
    near: bool,
    shade: f32,
}

struct Bubble {
    x: f32,
    y: f32,
    r: f32,
    vx: f32,
    vy: f32,
    phase: f32,
    /// Just spilled from under this surface: not caught by it again.
    skip: Option<Surface>,
}

/// Air caught under a panel, `x` from its left end.
struct Pocket {
    surface: Surface,
    x: f32,
    r: f32,
    drift: f32,
}

/// The underside of a panel, where bubbles get caught.
#[derive(Clone, Copy)]
struct Ceiling {
    surface: Surface,
    left: f32,
    bottom: f32,
    width: f32,
}

struct Kelp {
    x: f32,
    height: f32,
    width: f32,
    phase: f32,
    /// Lean from the pointer and its speed.
    bend: f32,
    swing: f32,
    shade: f32,
}

/// Plankton that glows where the water is stirred.
struct Speck {
    x: f32,
    y: f32,
    light: f32,
}

struct Spark {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum CrabState {
    /// Waiting to come out, for so many seconds.
    Away(f32),
    Walking,
    /// Sitting a while, snipping its claws.
    Resting(f32),
    /// In its shell, for so many seconds.
    Hiding(f32),
    /// Scuttling off from the pointer.
    Fleeing(f32),
    Falling,
}

struct Crab {
    state: CrabState,
    on: Option<Surface>,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    facing: f32,
    stride: f32,
    snip: f32,
}

struct Puff {
    x: f32,
    y: f32,
    r: f32,
    vx: f32,
    vy: f32,
    alpha: f32,
}

struct Whale {
    x: f32,
    y: f32,
    dir: f32,
    length: f32,
    speed: f32,
}

pub(crate) struct Sim {
    rng: Rng,
    last: Instant,
    dt: f32,
    t: f32,
    size: (f32, f32),
    snow: Vec<Snow>,
    jellies: Vec<Jelly>,
    fish: Vec<Fish>,
    bubbles: Vec<Bubble>,
    pockets: Vec<Pocket>,
    ceilings: Vec<Ceiling>,
    kelp: Vec<Kelp>,
    specks: Vec<Speck>,
    sparks: Vec<Spark>,
    crab: Crab,
    ink: Vec<Puff>,
    whale: Option<Whale>,
    next_whale: f32,
    caustics: Caustics,
    think: f32,
    think_target: f32,
    /// Fright from a failed turn, fading.
    panic: f32,
    /// Where the ink spread from.
    scare: Option<(f32, f32)>,
    /// A finished turn's wave of light, from 0 (left) to 1 (right).
    wave: Option<f32>,
    /// A finished turn's brighter light from above, fading.
    shine: f32,
    pointer: Option<(f32, f32)>,
    last_pointer: Option<(f32, f32)>,
    grounds: Vec<Ground>,
    composer: Option<Ground>,
    area: Option<Bounds<Pixels>>,
}

impl Sim {
    pub(crate) fn new(size: (f32, f32)) -> Self {
        let mut sim = Self {
            rng: Rng::seeded(),
            last: Instant::now(),
            dt: 0.,
            t: 0.,
            size,
            snow: Vec::new(),
            jellies: Vec::new(),
            fish: Vec::new(),
            bubbles: Vec::new(),
            pockets: Vec::new(),
            ceilings: Vec::new(),
            kelp: Vec::new(),
            specks: Vec::new(),
            sparks: Vec::new(),
            crab: Crab {
                state: CrabState::Away(5.),
                on: None,
                x: 0.,
                y: 0.,
                vx: 0.,
                vy: 0.,
                facing: 1.,
                stride: 0.,
                snip: 0.,
            },
            ink: Vec::new(),
            whale: None,
            next_whale: 40.,
            caustics: Caustics::default(),
            think: 0.,
            think_target: 0.,
            panic: 0.,
            scare: None,
            wave: None,
            shine: 0.,
            pointer: None,
            last_pointer: None,
            grounds: Vec::new(),
            composer: None,
            area: None,
        };
        sim.populate();
        sim
    }

    fn area_factor(&self) -> f32 {
        (self.size.0 * self.size.1 / 1_000_000.).max(0.3)
    }

    fn populate(&mut self) {
        let (width, height) = self.size;
        let area = self.area_factor();
        let rng = &mut self.rng;
        let snow = (180. * area).clamp(120., 420.) as usize;
        self.snow.truncate(snow);
        while self.snow.len() < snow {
            self.snow.push(Snow {
                x: rng.next() * width,
                y: rng.next() * height,
                r: 0.4 + rng.next().powi(2) * 1.2,
                alpha: 0.15 + rng.next() * 0.4,
                fall: 0.08 + rng.next() * 0.25,
                phase: rng.next() * TAU,
            });
        }
        self.specks.clear();
        for _ in 0..(300. * area).clamp(200., 640.) as usize {
            self.specks.push(Speck { x: rng.next() * width, y: rng.next() * height, light: 0. });
        }
        self.kelp.clear();
        let mut x = 10. + rng.next() * 30.;
        while x < width {
            let edge = ((x / width - 0.5).abs() * 2.).powi(2);
            self.kelp.push(Kelp {
                x,
                height: (70. + rng.next() * 150.) * (0.6 + edge * 0.8),
                width: 5. + rng.next() * 6.,
                phase: rng.next() * TAU,
                bend: 0.,
                swing: 0.,
                shade: rng.next(),
            });
            x += 34. + rng.next() * 60.;
        }
        if self.jellies.is_empty() {
            for index in 0..5 {
                let near = index < 2;
                let jelly = self.jelly(near, false);
                self.jellies.push(jelly);
            }
        }
        let near = (18. * area).clamp(14., 30.) as usize;
        let far = (12. * area).clamp(8., 20.) as usize;
        self.fish.clear();
        for index in 0..near + far {
            let near = index < near;
            let rng = &mut self.rng;
            let angle = rng.next() * TAU;
            self.fish.push(Fish {
                x: width * (0.3 + rng.next() * 0.4),
                y: height * (0.25 + rng.next() * 0.4),
                vx: angle.cos(),
                vy: angle.sin() * 0.4,
                size: if near { 11. + rng.next() * 5. } else { 6. + rng.next() * 3. },
                phase: rng.next() * TAU,
                near,
                shade: rng.next(),
            });
        }
    }

    fn jelly(&mut self, near: bool, entering: bool) -> Jelly {
        let (width, height) = self.size;
        let rng = &mut self.rng;
        let size = if near { 30. + rng.next() * 16. } else { 14. + rng.next() * 12. };
        let x = width * (0.08 + rng.next() * 0.84);
        let y = if entering { height + size * 2. } else { height * (0.15 + rng.next() * 0.7) };
        let count = if near { 7 } else { 5 };
        let links = if near { 10 } else { 7 };
        Jelly {
            x,
            y,
            vx: 0.,
            vy: 0.,
            size,
            phase: rng.next() * TAU,
            rate: 1.2 + rng.next() * 0.8,
            hue: [0.5, 0.55, 0.8, 0.88][(rng.next() * 4.) as usize % 4],
            near,
            glow: 0.,
            tentacles: (0..count).map(|_| vec![(x, y); links]).collect(),
        }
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
        self.last_pointer = self.pointer;
        self.pointer = window.is_window_hovered().then(|| {
            let position = window.mouse_position();
            (f32::from(position.x), f32::from(position.y))
        });
        let k = self.dt * 60.;
        self.think += (self.think_target - self.think) * (0.03 * k).min(1.);
        self.panic = (self.panic - self.dt / 4.).max(0.);
        self.shine = (self.shine - self.dt / 8.).max(0.);
        if let Some(wave) = &mut self.wave {
            *wave += self.dt / 2.6;
            if *wave > 1.2 {
                self.wave = None;
            }
        }
        self.step_snow(k);
        self.step_kelp(k);
        self.step_jellies(k);
        self.step_fish(k);
        self.step_whale(k);
        self.caustics.update(self.size, self.t, 0.7 + self.shine * 0.4);
    }

    fn moved(&self) -> f32 {
        match (self.pointer, self.last_pointer) {
            (Some((x, y)), Some((px, py))) => (x - px).hypot(y - py),
            _ => 0.,
        }
    }

    fn step_snow(&mut self, k: f32) {
        let (width, height) = self.size;
        for flake in &mut self.snow {
            flake.y += flake.fall * k;
            flake.x += (self.t * 0.3 + flake.phase).sin() * 0.08 * k;
            if flake.y > height + 4. {
                flake.y = -4.;
                flake.x = self.rng.next() * width;
            }
        }
    }

    fn step_kelp(&mut self, k: f32) {
        let height = self.size.1;
        let moved = self.moved();
        for kelp in &mut self.kelp {
            let mut push = 0.;
            if let Some((px, py)) = self.pointer {
                let dx = kelp.x - px;
                if dx.abs() < 70. && py > height - kelp.height - 20. {
                    push = dx.signum() * (1. - dx.abs() / 70.) * (14. + moved.min(30.) * 1.4);
                }
            }
            // A spring: leans with the push and sways back past upright.
            kelp.swing += ((push - kelp.bend) * 0.03 - kelp.swing * 0.08) * k;
            kelp.bend += kelp.swing * k;
        }
    }

    fn step_jellies(&mut self, k: f32) {
        let width = self.size.0;
        let t = self.t;
        let mut respawn = Vec::new();
        for (index, jelly) in self.jellies.iter_mut().enumerate() {
            let squeeze = jelly.squeeze(t);
            let thrust = 0.05 * (1. + self.think * 0.6) * (1. - self.panic * 0.5);
            jelly.vy += (-thrust * squeeze + 0.007) * k;
            jelly.vx += (t * 0.11 + jelly.phase).sin() * 0.0025 * k;
            if jelly.near
                && let Some((px, py)) = self.pointer
            {
                let (dx, dy) = (jelly.x - px, jelly.y - py);
                let distance = dx.hypot(dy).max(1.);
                if distance < 150. {
                    jelly.vx += dx / distance * 0.012 * k;
                    jelly.vy += dy / distance * 0.008 * k;
                    jelly.glow = (jelly.glow + 0.04 * k).min(1.);
                }
            }
            jelly.glow = (jelly.glow - 0.008 * k).max(0.);
            let damping = 0.985f32.powf(k);
            jelly.vx *= damping;
            jelly.vy *= damping;
            jelly.x += jelly.vx * k;
            jelly.y += jelly.vy * k;
            if jelly.y < -jelly.size * 4. || jelly.x < -120. || jelly.x > width + 120. {
                respawn.push(index);
                continue;
            }
            // Tentacles: each link follows the one above, sinking and waving.
            let reach = jelly.size * 0.16;
            let bell = jelly.size * (1. - 0.16 * squeeze);
            let count = jelly.tentacles.len();
            for (strand, links) in jelly.tentacles.iter_mut().enumerate() {
                let across = strand as f32 / (count - 1).max(1) as f32 - 0.5;
                links[0] = (jelly.x + across * bell * 0.85, jelly.y + jelly.size * 0.04);
                for link in 1..links.len() {
                    let (ax, ay) = links[link - 1];
                    let (mut x, mut y) = links[link];
                    y += 0.4 * k;
                    x += (t * 1.4 + link as f32 * 0.55 + strand as f32).sin() * 0.18 * k;
                    let (dx, dy) = (x - ax, y - ay);
                    let distance = dx.hypot(dy).max(0.01);
                    links[link] = (ax + dx / distance * reach, ay + dy / distance * reach);
                }
            }
        }
        for index in respawn {
            let near = self.jellies[index].near;
            self.jellies[index] = self.jelly(near, true);
        }
    }

    fn step_fish(&mut self, k: f32) {
        let (width, height) = self.size;
        let count = self.fish.len();
        let orbit = self
            .composer
            .filter(|_| self.think > 0.05)
            .map(|ground| (ground.left + ground.width / 2., ground.top - 190.));
        let mut forces = vec![(0f32, 0f32); count];
        for (i, force) in forces.iter_mut().enumerate() {
            let a = &self.fish[i];
            let (mut sx, mut sy, mut ax, mut ay, mut cx, mut cy, mut seen) = (0., 0., 0., 0., 0., 0., 0.);
            for (j, b) in self.fish.iter().enumerate() {
                if i == j || a.near != b.near {
                    continue;
                }
                let (dx, dy) = (b.x - a.x, b.y - a.y);
                let distance = dx.hypot(dy);
                let room = if a.near { 18. } else { 11. };
                if distance < room && distance > 0.01 {
                    sx -= dx / distance * (room - distance) / room;
                    sy -= dy / distance * (room - distance) / room;
                }
                if distance < 80. {
                    ax += b.vx;
                    ay += b.vy;
                    cx += b.x;
                    cy += b.y;
                    seen += 1.;
                }
            }
            let mut fx = sx * 0.1 + self.rng.spread(0.05);
            let mut fy = sy * 0.1 + self.rng.spread(0.05);
            if seen > 0. {
                fx += (ax / seen - a.vx) * 0.03 + (cx / seen - a.x) * 0.0006;
                fy += (ay / seen - a.vy) * 0.03 + (cy / seen - a.y) * 0.0006;
            }
            let margin = 70.;
            if a.x < margin {
                fx += 0.05;
            } else if a.x > width - margin {
                fx -= 0.05;
            }
            if a.y < margin * 0.6 {
                fy += 0.05;
            } else if a.y > height - margin * 1.6 {
                fy -= 0.05;
            }
            let dangers = [self.pointer.filter(|_| a.near), self.scare.filter(|_| self.panic > 0.)];
            for (dx, dy, reach) in dangers.iter().flatten().map(|(x, y)| (a.x - x, a.y - y, 140.)) {
                let distance = dx.hypot(dy).max(1.);
                if distance < reach * (1. + self.panic * 2.) {
                    let push = 0.3 * (1. - distance / (reach * (1. + self.panic * 2.))) * (1. + self.panic);
                    fx += dx / distance * push;
                    fy += dy / distance * push;
                }
            }
            if let Some((ox, oy)) = orbit {
                // Circle the composer like a bait ball.
                let (dx, dy) = (a.x - ox, a.y - oy);
                let distance = dx.hypot(dy).max(1.);
                let radius = if a.near { 130. } else { 90. };
                let pull = (distance - radius) / distance * 0.004 * self.think;
                fx += -dx * pull + -dy / distance * 0.07 * self.think;
                fy += -dy * pull + dx / distance * 0.07 * self.think;
            }
            *force = (fx, fy);
        }
        let top = 2.2 + self.panic * 3.5 + self.think * 0.8;
        for (fish, (fx, fy)) in self.fish.iter_mut().zip(forces) {
            fish.vx += fx * k;
            fish.vy += fy * k;
            fish.vy *= 0.985f32.powf(k);
            let speed = fish.vx.hypot(fish.vy).max(0.01);
            let clamped = speed.clamp(0.7, top);
            fish.vx *= clamped / speed;
            fish.vy *= clamped / speed;
            let pace = if fish.near { 1. } else { 0.6 };
            fish.x += fish.vx * k * pace;
            fish.y += fish.vy * k * pace;
            fish.phase += (0.15 + speed * 0.08) * k;
        }
    }

    fn step_whale(&mut self, k: f32) {
        let width = self.size.0;
        self.next_whale -= self.dt;
        if self.whale.is_none() && self.next_whale <= 0. {
            self.next_whale = 150. + self.rng.next() * 120.;
            self.launch_whale();
        }
        if let Some(whale) = &mut self.whale {
            whale.x += whale.dir * whale.speed * k;
            whale.y += (self.t * 0.3).sin() * 0.05 * k;
            if whale.x < -whale.length || whale.x > width + whale.length {
                self.whale = None;
            }
        }
    }

    fn launch_whale(&mut self) {
        let (width, height) = self.size;
        let dir = if self.rng.next() < 0.5 { 1. } else { -1. };
        let length = (width * 0.42).clamp(320., 760.);
        self.whale = Some(Whale {
            x: if dir > 0. { -length * 0.6 } else { width + length * 0.6 },
            y: height * (0.26 + self.rng.next() * 0.18),
            dir,
            length,
            speed: (width + length * 1.2) / (17. * 60.),
        });
    }

    pub(crate) fn paint_back(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        paint::back(self, bounds, window);
    }

    pub(crate) fn frame(&mut self, view: &View, covered: bool, window: &mut Window) {
        self.grounds.clone_from(&view.grounds);
        self.composer = view.grounds.iter().copied().find(|ground| ground.surface == Surface::Composer);
        self.area = view.area;
        self.ceilings = view
            .framed
            .iter()
            .filter(|(surface, bounds)| match surface {
                Surface::Composer => true,
                Surface::Message(_) => view.area.is_some_and(|area| {
                    bounds.bottom() > area.top() + gpui::px(6.) && bounds.bottom() < area.bottom()
                }),
                _ => false,
            })
            .map(|(surface, bounds)| Ceiling {
                surface: *surface,
                left: f32::from(bounds.left()) + 8.,
                bottom: f32::from(bounds.bottom()),
                width: (f32::from(bounds.size.width) - 16.).max(8.),
            })
            .collect();
        let k = self.dt * 60.;
        self.step_bubbles(k);
        self.step_pockets(k);
        self.step_glow(k);
        self.step_crab(k);
        self.step_ink(k);
        if !covered {
            paint::front(self, view, window);
        }
        for image in self.caustics.take_stale() {
            let _ = window.drop_image(image);
        }
    }

    fn bubble(&mut self, x: f32, y: f32, r: f32) {
        let rng = &mut self.rng;
        self.bubbles.push(Bubble {
            x,
            y,
            r,
            vx: rng.spread(0.3),
            vy: -0.3,
            phase: rng.next() * TAU,
            skip: None,
        });
    }

    fn step_bubbles(&mut self, k: f32) {
        let (width, height) = self.size;
        let rate = 2.2 * self.area_factor() + self.think * 7.;
        if self.bubbles.len() < 160 && self.rng.next() < rate * self.dt {
            let r = 1.4 + self.rng.next().powi(2) * 4.5;
            let from_composer = self.think > 0.3 && self.rng.next() < 0.7;
            match self.composer.filter(|_| from_composer) {
                Some(ground) => {
                    let x = ground.left + ground.width * (0.1 + self.rng.next() * 0.8);
                    self.bubble(x, ground.top - 2., r);
                }
                None if self.rng.next() < 0.35 && !self.kelp.is_empty() => {
                    let index = (self.rng.next() * self.kelp.len() as f32) as usize % self.kelp.len();
                    let (x, y) = paint::kelp_tip(&self.kelp[index], self.t, height);
                    self.bubble(x, y, r * 0.7);
                }
                None => {
                    let x = self.rng.next() * width;
                    self.bubble(x, height + 6., r);
                }
            }
        }
        let t = self.t;
        let mut caught = Vec::new();
        for (index, bubble) in self.bubbles.iter_mut().enumerate() {
            let rise = -(0.45 + bubble.r * 0.17) * (1. + self.think * 0.2);
            bubble.vy += (rise - bubble.vy) * (0.05 * k).min(1.);
            bubble.vx += ((t * 2.1 + bubble.phase).sin() * 0.25 - bubble.vx) * (0.05 * k).min(1.);
            let before = bubble.y;
            bubble.x += bubble.vx * k;
            bubble.y += bubble.vy * k;
            for ceiling in &self.ceilings {
                if Some(ceiling.surface) == bubble.skip {
                    continue;
                }
                let under = bubble.x > ceiling.left && bubble.x < ceiling.left + ceiling.width;
                if under && before >= ceiling.bottom && bubble.y < ceiling.bottom {
                    caught.push((index, *ceiling));
                    break;
                }
            }
        }
        for (index, ceiling) in caught.into_iter().rev() {
            let bubble = self.bubbles.swap_remove(index);
            let x = bubble.x - ceiling.left;
            let toward = if x < ceiling.width / 2. { -1. } else { 1. };
            let drift = toward * (0.08 + self.rng.next() * 0.12);
            self.pockets.push(Pocket { surface: ceiling.surface, x, r: bubble.r, drift });
        }
        self.bubbles.retain(|bubble| bubble.y > -12.);
    }

    fn step_pockets(&mut self, k: f32) {
        let ceilings = &self.ceilings;
        self.pockets.retain(|pocket| ceilings.iter().any(|ceiling| ceiling.surface == pocket.surface));
        self.pockets.sort_by(|a, b| {
            let surface = |pocket: &Pocket| match pocket.surface {
                Surface::Message(row) => row + 1,
                _ => 0,
            };
            surface(a).cmp(&surface(b)).then(a.x.total_cmp(&b.x))
        });
        // Neighbours that touch run together into one bigger pocket.
        let mut index = 1;
        while index < self.pockets.len() {
            let (a, b) = (&self.pockets[index - 1], &self.pockets[index]);
            if a.surface == b.surface && b.x - a.x < (a.r + b.r) * 0.8 {
                let (ra, rb) = (a.r * a.r, b.r * b.r);
                let merged = Pocket {
                    surface: a.surface,
                    x: (a.x * ra + b.x * rb) / (ra + rb),
                    r: (ra + rb).sqrt().min(11.),
                    drift: if ra > rb { a.drift } else { b.drift },
                };
                self.pockets[index - 1] = merged;
                self.pockets.remove(index);
            } else {
                index += 1;
            }
        }
        let pointer = self.pointer;
        let mut freed = Vec::new();
        for (index, pocket) in self.pockets.iter_mut().enumerate() {
            let Some(ceiling) = self.ceilings.iter().find(|ceiling| ceiling.surface == pocket.surface) else {
                continue;
            };
            // Big pockets slide faster, and the biggest wobble loose.
            pocket.x += pocket.drift * (0.6 + pocket.r * 0.12) * k;
            let (x, y) = (ceiling.left + pocket.x, ceiling.bottom + pocket.r * 0.7);
            let poked = pointer.is_some_and(|(px, py)| (px - x).hypot(py - y) < pocket.r + 14.);
            let spilled = pocket.x < -pocket.r * 0.2 || pocket.x > ceiling.width + pocket.r * 0.2;
            if poked || spilled || (pocket.r > 9. && self.rng.next() < 0.004 * k) {
                freed.push((index, x, y, pocket.r, pocket.drift.signum(), pocket.surface));
            }
        }
        for (index, x, y, r, side, surface) in freed.into_iter().rev() {
            self.pockets.remove(index);
            let rng = &mut self.rng;
            // A big pocket breaks up as it goes.
            let parts = if r > 6. { 3 } else { 1 };
            for part in 0..parts {
                let piece = r / (parts as f32).sqrt();
                self.bubbles.push(Bubble {
                    x: x + side * (part as f32 * piece),
                    y: y + 2.,
                    r: piece,
                    vx: side * (0.6 + rng.next() * 0.6),
                    vy: -0.2,
                    phase: rng.next() * TAU,
                    skip: Some(surface),
                });
            }
        }
    }

    fn step_glow(&mut self, k: f32) {
        let width = self.size.0;
        let moved = self.moved();
        let fade = 0.965f32.powf(k);
        let wave = self.wave.map(|wave| wave * width);
        for speck in &mut self.specks {
            speck.light *= fade;
            if let Some((px, py)) = self.pointer
                && moved > 0.5
            {
                let distance = (speck.x - px).hypot(speck.y - py);
                if distance < 90. {
                    speck.light = speck.light.max((1. - distance / 90.) * (0.5 + (moved * 0.05).min(0.5)));
                }
            }
            if let Some(front) = wave
                && (speck.x - front).abs() < 26.
            {
                speck.light = speck.light.max(0.95);
            }
        }
        if let Some((px, py)) = self.pointer
            && moved > 3.
            && self.sparks.len() < 160
        {
            for _ in 0..((moved / 12.) as usize).clamp(1, 3) {
                let rng = &mut self.rng;
                self.sparks.push(Spark {
                    x: px + rng.spread(10.),
                    y: py + rng.spread(10.),
                    vx: rng.spread(0.4),
                    vy: rng.spread(0.4) - 0.1,
                    life: 1.,
                });
            }
        }
        for spark in &mut self.sparks {
            spark.x += spark.vx * k;
            spark.y += spark.vy * k;
            spark.life -= 0.018 * k;
        }
        self.sparks.retain(|spark| spark.life > 0.);
    }

    fn step_crab(&mut self, k: f32) {
        let dt = self.dt;
        let height = self.size.1;
        let crab = &mut self.crab;
        crab.snip = (crab.snip - dt).max(0.);
        let ground = crab.on.and_then(|surface| self.grounds.iter().copied().find(|ground| ground.surface == surface));
        if crab.on.is_some() && ground.is_none() && !matches!(crab.state, CrabState::Away(_)) {
            // Its panel scrolled away or closed: it goes too, for now.
            crab.state = CrabState::Away(6. + self.rng.next() * 8.);
            crab.on = None;
        }
        let near = self.pointer.is_some_and(|(px, py)| (px - crab.x).hypot(py - (crab.y - 8.)) < 64.);
        match crab.state {
            CrabState::Away(left) => {
                let home = self.composer.or_else(|| self.grounds.first().copied());
                match home {
                    Some(home) if left <= 0. => {
                        crab.on = Some(home.surface);
                        crab.x = home.left + home.width * (0.15 + self.rng.next() * 0.7);
                        crab.y = home.top;
                        crab.facing = if self.rng.next() < 0.5 { -1. } else { 1. };
                        crab.state = CrabState::Walking;
                    }
                    _ => crab.state = CrabState::Away(left - dt),
                }
            }
            CrabState::Hiding(left) => {
                if let Some(ground) = ground {
                    crab.y = ground.top;
                }
                if left <= 0. {
                    crab.state = CrabState::Fleeing(1.6);
                    if let Some((px, _)) = self.pointer {
                        crab.facing = if crab.x >= px { 1. } else { -1. };
                    }
                } else {
                    crab.state = CrabState::Hiding(left - dt);
                }
            }
            CrabState::Walking | CrabState::Resting(_) | CrabState::Fleeing(_) => {
                let Some(ground) = ground else {
                    return;
                };
                if near && !matches!(crab.state, CrabState::Fleeing(_)) {
                    crab.state = CrabState::Hiding(1.8);
                    return;
                }
                crab.y = ground.top;
                let speed = match crab.state {
                    CrabState::Walking => 0.4,
                    CrabState::Fleeing(_) => 1.7,
                    _ => 0.,
                };
                crab.x += crab.facing * speed * k;
                crab.stride += speed * 0.3 * k;
                crab.state = match crab.state {
                    CrabState::Resting(left) if left <= 0. => CrabState::Walking,
                    CrabState::Resting(left) => CrabState::Resting(left - dt),
                    CrabState::Fleeing(left) if left <= 0. => CrabState::Walking,
                    CrabState::Fleeing(left) => CrabState::Fleeing(left - dt),
                    CrabState::Walking if self.rng.next() < 0.004 * k => {
                        crab.snip = 1.2;
                        CrabState::Resting(1.5 + self.rng.next() * 2.5)
                    }
                    state => state,
                };
                let (start, end) = (ground.left + 6., ground.left + ground.width - 6.);
                if crab.x < start || crab.x > end {
                    if self.rng.next() < 0.35 || matches!(crab.state, CrabState::Fleeing(_)) {
                        crab.state = CrabState::Falling;
                        crab.on = None;
                        crab.vx = crab.facing * 0.7;
                        crab.vy = -1.2;
                    } else {
                        crab.x = crab.x.clamp(start, end);
                        crab.facing = -crab.facing;
                    }
                }
            }
            CrabState::Falling => {
                let before = crab.y;
                crab.vy += 0.2 * k;
                crab.x += crab.vx * k;
                crab.y += crab.vy * k;
                let landing = self.grounds.iter().copied().find(|ground| {
                    crab.x > ground.left && crab.x < ground.left + ground.width && before <= ground.top && crab.y >= ground.top
                });
                if let Some(ground) = landing {
                    crab.on = Some(ground.surface);
                    crab.y = ground.top;
                    crab.state = CrabState::Resting(0.8);
                } else if crab.y > height + 30. {
                    crab.state = CrabState::Away(8. + self.rng.next() * 10.);
                }
            }
        }
    }

    fn step_ink(&mut self, k: f32) {
        for puff in &mut self.ink {
            puff.x += puff.vx * k;
            puff.y += puff.vy * k;
            let drag = 0.965f32.powf(k);
            puff.vx *= drag;
            puff.vy *= drag;
            puff.r += 0.32 * k;
            puff.alpha -= 0.0032 * k;
        }
        self.ink.retain(|puff| puff.alpha > 0.);
        if self.ink.is_empty() {
            self.scare = None;
        }
    }

    pub(crate) fn set_thinking(&mut self, on: bool) {
        self.think_target = if on { 1. } else { 0. };
    }

    /// A puff of bubbles from the composer; the crab gets excited.
    pub(crate) fn tool_call(&mut self) {
        let (x, y, width) = match self.composer {
            Some(ground) => (ground.left + ground.width / 2., ground.top - 2., ground.width),
            None => (self.size.0 / 2., self.size.1 - 80., self.size.0 / 3.),
        };
        for _ in 0..14 {
            let r = 1.5 + self.rng.next() * 3.5;
            let at = x + self.rng.spread(width * 0.5);
            let lift = self.rng.next() * 10.;
            self.bubble(at, y - lift, r);
        }
        self.crab.snip = 1.6;
        if let CrabState::Away(left) = self.crab.state {
            self.crab.state = CrabState::Away(left.min(0.5));
        }
    }

    /// A whale through the deep, more light from above, a wave of glow.
    pub(crate) fn complete(&mut self) {
        if self.whale.is_none() {
            self.launch_whale();
        }
        self.shine = 1.;
        self.wave = Some(-0.05);
        for jelly in &mut self.jellies {
            jelly.glow = 1.;
        }
    }

    /// A cloud of ink; everything flees it.
    pub(crate) fn error(&mut self) {
        let center = self.area.map_or((self.size.0 / 2., self.size.1 / 2.), |area| {
            (f32::from(area.center().x), f32::from(area.center().y))
        });
        for _ in 0..28 {
            let angle = self.rng.next() * TAU;
            let speed = 0.5 + self.rng.next() * 2.6;
            self.ink.push(Puff {
                x: center.0 + self.rng.spread(30.),
                y: center.1 + self.rng.spread(30.),
                r: 10. + self.rng.next() * 22.,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed * 0.7,
                alpha: 0.42 + self.rng.next() * 0.2,
            });
        }
        self.scare = Some(center);
        self.panic = 1.;
        if matches!(self.crab.state, CrabState::Walking | CrabState::Resting(_)) {
            self.crab.state = CrabState::Hiding(3.);
        }
    }

    pub(crate) fn into_images(self) -> Vec<Arc<RenderImage>> {
        self.caustics.into_images()
    }
}

/// A point `along` (0 to 1) a curve, swayed sideways.
fn sway(t: f32, phase: f32, along: f32) -> f32 {
    (t * 0.9 + phase + along * 2.4).sin() * along.powf(1.5) + (t * 0.47 + phase * 1.7).sin() * along * 0.5
}
