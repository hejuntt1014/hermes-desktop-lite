//! 小克: a night sky that thinks. Warm stars drift and link into
//! constellations whenever they come near one another, and small signals run
//! along the links like thoughts. The pointer is a star too: nearby stars
//! lean in and link to it, fireflies come to circle it when it rests, and it
//! leaves gold dust as it moves. The far sky shifts a little against the
//! pointer. The agent drives it: a running turn fires the links in cascades,
//! a tool call sends a comet from the composer to a star, a finished turn
//! draws a new constellation across the sky, a failed one turns the links red
//! and shakes a few stars loose.
//!
//! - `paint`: drawing a frame.

mod paint;

use std::time::Instant;

use gpui::{Bounds, Hsla, Pixels, Styled, Window};

use crate::ambience::{Rng, Surface, View};

const fn tint(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

const GOLD: Hsla = tint(0.1, 0.85, 0.7, 1.);
const EMBER: Hsla = tint(0.07, 0.9, 0.62, 1.);
const STARLIGHT: Hsla = tint(0.12, 0.5, 0.93, 1.);
const ALARM: Hsla = tint(0., 0.85, 0.64, 1.);

/// Stars closer than this link up.
const LINK: f32 = 150.;
/// The pointer links to stars this close.
const REACH: f32 = 190.;

/// The backdrop veil, top and bottom: deep indigo over a warm horizon.
pub(crate) const VEIL: (u32, u32) = (0x141427, 0x2b1e2d);

/// Smoked glass with a warm glow rising from below and a gold hairline on top.
pub(crate) fn glass<E: Styled>(element: E, corners: [f32; 4], strong: bool) -> E {
    let (top, bottom) = if strong { (0.66, 0.6) } else { (0.5, 0.44) };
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
            165.,
            gpui::linear_color_stop(tint(0.7, 0.3, 0.16, top), 0.),
            gpui::linear_color_stop(tint(0.02, 0.28, 0.13, bottom), 1.),
        ))
        .shadow(vec![
            shadow(tint(0.7, 0.5, 0.04, 0.45), 16., 34., false),
            shadow(tint(0.7, 0.5, 0.04, 0.25), 3., 8., false),
            shadow(tint(0.1, 0.7, 0.8, 0.2), 1.2, 0., true),
            shadow(tint(0.05, 0.7, 0.45, 0.12), -12., 22., true),
        ])
}

pub(crate) fn edge(focused: bool) -> Hsla {
    if focused { tint(0.08, 0.85, 0.66, 0.85) } else { tint(0.1, 0.6, 0.8, 0.14) }
}

/// A far star: twinkles in place, shifted against the pointer by its depth.
struct Star {
    x: f32,
    y: f32,
    r: f32,
    alpha: f32,
    phase: f32,
    rate: f32,
    depth: f32,
}

/// A star of the thinking sky.
struct Node {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    r: f32,
    phase: f32,
    /// Lit up by a signal or a comet; fades.
    flare: f32,
    /// Fades in after the star appears.
    fade: f32,
}

/// A signal running along a link, `at` of the way from one star to the other.
struct Pulse {
    from: usize,
    to: usize,
    at: f32,
    speed: f32,
    /// Further links it may jump on arrival.
    hops: u8,
}

/// A shooting star, or a star shaken loose.
struct Streak {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    falls: bool,
    color: Hsla,
    trail: Vec<(f32, f32)>,
}

/// A tool call's comet, flying from the composer to a star.
struct Comet {
    from: (f32, f32),
    to: usize,
    at: f32,
    trail: Vec<(f32, f32)>,
}

struct Ripple {
    x: f32,
    y: f32,
    age: f32,
    color: Hsla,
}

/// A firefly in front of the interface.
struct Ember {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    phase: f32,
    rate: f32,
}

/// Gold dust left by the pointer.
struct Dust {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    age: f32,
}

/// The constellation a finished turn draws, star by star.
struct Figure {
    stars: Vec<usize>,
    age: f32,
}

pub(crate) struct Sim {
    rng: Rng,
    last: Instant,
    dt: f32,
    t: f32,
    size: (f32, f32),
    stars: Vec<Star>,
    nodes: Vec<Node>,
    /// Linked pairs this frame and how strongly.
    edges: Vec<(usize, usize, f32)>,
    pulses: Vec<Pulse>,
    streaks: Vec<Streak>,
    comets: Vec<Comet>,
    ripples: Vec<Ripple>,
    embers: Vec<Ember>,
    dust: Vec<Dust>,
    figure: Option<Figure>,
    think: f32,
    think_target: f32,
    /// A failed turn's red, fading.
    alarm: f32,
    /// A finished turn's glow, fading.
    bloom: f32,
    next_streak: f32,
    pointer: Option<(f32, f32)>,
    last_pointer: Option<(f32, f32)>,
    /// Seconds the pointer has rested.
    still: f32,
    parallax: (f32, f32),
    composer: Option<(f32, f32)>,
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
            stars: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            pulses: Vec::new(),
            streaks: Vec::new(),
            comets: Vec::new(),
            ripples: Vec::new(),
            embers: Vec::new(),
            dust: Vec::new(),
            figure: None,
            think: 0.,
            think_target: 0.,
            alarm: 0.,
            bloom: 0.,
            next_streak: 4.,
            pointer: None,
            last_pointer: None,
            still: 0.,
            parallax: (0., 0.),
            composer: None,
            area: None,
        };
        sim.populate();
        sim
    }

    fn populate(&mut self) {
        let (width, height) = self.size;
        let area = (width * height / 1_000_000.).max(0.3);
        let stars = (170. * area).clamp(120., 420.) as usize;
        self.stars.truncate(stars);
        while self.stars.len() < stars {
            let rng = &mut self.rng;
            self.stars.push(Star {
                x: rng.next() * width,
                y: rng.next() * height,
                r: 0.35 + rng.next().powi(3) * 1.3,
                alpha: 0.25 + rng.next() * 0.6,
                phase: rng.next() * std::f32::consts::TAU,
                rate: 0.4 + rng.next() * 1.8,
                depth: 0.2 + rng.next() * 0.8,
            });
        }
        let nodes = (30. * area).clamp(22., 64.) as usize;
        self.nodes.truncate(nodes);
        self.pulses.clear();
        self.figure = None;
        while self.nodes.len() < nodes {
            let node = self.node(1.);
            self.nodes.push(node);
        }
        while self.embers.len() < 9 {
            let rng = &mut self.rng;
            self.embers.push(Ember {
                x: rng.next() * width,
                y: rng.next() * height,
                vx: rng.spread(1.),
                vy: rng.spread(1.),
                phase: rng.next() * std::f32::consts::TAU,
                rate: 0.8 + rng.next() * 1.6,
            });
        }
    }

    fn node(&mut self, fade: f32) -> Node {
        let (width, height) = self.size;
        let rng = &mut self.rng;
        Node {
            x: rng.next() * width,
            y: rng.next() * height,
            vx: rng.spread(0.3),
            vy: rng.spread(0.3),
            r: 1.2 + rng.next() * 1.2,
            phase: rng.next() * std::f32::consts::TAU,
            flare: 0.,
            fade,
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
        let moved = self.moved();
        self.still = if moved > 1. { 0. } else { self.still + self.dt };
        let k = self.dt * 60.;
        self.think += (self.think_target - self.think) * (0.03 * k).min(1.);
        self.alarm = (self.alarm - self.dt / 2.5).max(0.);
        self.bloom = (self.bloom - self.dt / 6.).max(0.);
        let (width, height) = self.size;
        let target = self.pointer.map_or((0., 0.), |(x, y)| ((width / 2. - x) * 0.018, (height / 2. - y) * 0.018));
        let ease = (0.04 * k).min(1.);
        self.parallax.0 += (target.0 - self.parallax.0) * ease;
        self.parallax.1 += (target.1 - self.parallax.1) * ease;
        self.step_nodes(k);
        self.link();
        self.step_pulses(k);
        self.step_streaks(k);
        if let Some(figure) = &mut self.figure {
            figure.age += self.dt;
            if figure.age > 8. {
                self.figure = None;
            }
        }
    }

    fn moved(&self) -> f32 {
        match (self.pointer, self.last_pointer) {
            (Some((x, y)), Some((px, py))) => (x - px).hypot(y - py),
            _ => 0.,
        }
    }

    fn step_nodes(&mut self, k: f32) {
        let (width, height) = self.size;
        let energy = 1. + self.think * 1.6;
        let limit = 0.32 * energy;
        for node in &mut self.nodes {
            node.vx += self.rng.spread(0.02) * k;
            node.vy += self.rng.spread(0.02) * k;
            if let Some((px, py)) = self.pointer {
                let (dx, dy) = (px - node.x, py - node.y);
                let distance = dx.hypot(dy).max(1.);
                // Curious from afar, shy up close.
                let pull = if distance < 34. { -0.03 } else if distance < REACH { 0.004 } else { 0. };
                node.vx += dx / distance * pull * k;
                node.vy += dy / distance * pull * k;
            }
            let speed = node.vx.hypot(node.vy);
            if speed > limit {
                node.vx *= limit / speed;
                node.vy *= limit / speed;
            }
            node.x += node.vx * k * energy;
            node.y += node.vy * k * energy;
            if node.x < -20. || node.x > width + 20. {
                node.vx = -node.vx;
                node.x = node.x.clamp(-20., width + 20.);
            }
            if node.y < -20. || node.y > height + 20. {
                node.vy = -node.vy;
                node.y = node.y.clamp(-20., height + 20.);
            }
            node.flare = (node.flare - 0.018 * k).max(0.);
            node.fade = (node.fade + 0.008 * k).min(1.);
        }
    }

    fn link(&mut self) {
        self.edges.clear();
        for i in 0..self.nodes.len() {
            for j in i + 1..self.nodes.len() {
                let (a, b) = (&self.nodes[i], &self.nodes[j]);
                let distance = (a.x - b.x).hypot(a.y - b.y);
                if distance < LINK {
                    let strength = (1. - distance / LINK).powf(1.4) * a.fade.min(b.fade);
                    self.edges.push((i, j, strength));
                }
            }
        }
    }

    fn step_pulses(&mut self, k: f32) {
        let rate = 0.5 + self.think * 7.;
        if self.pulses.len() < 60 && !self.edges.is_empty() && self.rng.next() < rate * self.dt {
            let (a, b, strength) = self.edges[(self.rng.next() * self.edges.len() as f32) as usize % self.edges.len()];
            if strength > 0.2 {
                let (from, to) = if self.rng.next() < 0.5 { (a, b) } else { (b, a) };
                let hops = if self.think > 0.3 { 3 } else { 1 };
                self.pulses.push(Pulse { from, to, at: 0., speed: 0.9 + self.rng.next() * 0.9, hops });
            }
        }
        let boost = 1. + self.think;
        let mut arrived = Vec::new();
        let nodes = &self.nodes;
        self.pulses.retain_mut(|pulse| {
            pulse.at += pulse.speed * boost * k / 60.;
            let (a, b) = (&nodes[pulse.from], &nodes[pulse.to]);
            if (a.x - b.x).hypot(a.y - b.y) > LINK * 1.15 {
                return false;
            }
            if pulse.at >= 1. {
                arrived.push((pulse.from, pulse.to, pulse.hops));
                return false;
            }
            true
        });
        for (from, to, hops) in arrived {
            let node = &mut self.nodes[to];
            node.flare = node.flare.max(0.7);
            if hops > 1 {
                let next: Vec<usize> = self
                    .edges
                    .iter()
                    .filter_map(|&(a, b, _)| match (a == to, b == to) {
                        (true, _) if b != from => Some(b),
                        (_, true) if a != from => Some(a),
                        _ => None,
                    })
                    .collect();
                if !next.is_empty() {
                    let pick = next[(self.rng.next() * next.len() as f32) as usize % next.len()];
                    self.pulses.push(Pulse { from: to, to: pick, at: 0., speed: 1. + self.rng.next() * 0.8, hops: hops - 1 });
                }
            }
        }
    }

    fn step_streaks(&mut self, k: f32) {
        self.next_streak -= self.dt * (1. + self.think * 2.);
        if self.next_streak <= 0. {
            self.next_streak = 5. + self.rng.next() * 10.;
            self.shooting_star();
        }
        for streak in &mut self.streaks {
            streak.trail.push((streak.x, streak.y));
            if streak.trail.len() > 16 {
                streak.trail.remove(0);
            }
            if streak.falls {
                streak.vy += 0.18 * k;
            }
            streak.x += streak.vx * k;
            streak.y += streak.vy * k;
            streak.life -= if streak.falls { 0.016 } else { 0.03 } * k;
        }
        self.streaks.retain(|streak| streak.life > 0.);
    }

    fn shooting_star(&mut self) {
        let (width, height) = self.size;
        let rng = &mut self.rng;
        let side = if rng.next() < 0.5 { 1. } else { -1. };
        let angle = 0.3 + rng.next() * 0.35;
        let speed = 11. + rng.next() * 5.;
        self.streaks.push(Streak {
            x: width * (0.15 + rng.next() * 0.7),
            y: height * rng.next() * 0.35,
            vx: angle.cos() * speed * side,
            vy: angle.sin() * speed,
            life: 1.,
            falls: false,
            color: STARLIGHT,
            trail: Vec::new(),
        });
    }

    pub(crate) fn paint_back(&self, _: Bounds<Pixels>, window: &mut Window) {
        paint::back(self, window);
    }

    pub(crate) fn frame(&mut self, view: &View, covered: bool, window: &mut Window) {
        self.area = view.area;
        self.composer = view
            .grounds
            .iter()
            .find(|ground| ground.surface == Surface::Composer)
            .map(|ground| (ground.left + ground.width / 2., ground.top));
        let k = self.dt * 60.;
        self.step_embers(k);
        self.step_dust(k);
        self.step_comets(k);
        for ripple in &mut self.ripples {
            ripple.age += self.dt / 1.2;
        }
        self.ripples.retain(|ripple| ripple.age < 1.);
        if !covered {
            paint::front(self, view, window);
        }
    }

    fn step_embers(&mut self, k: f32) {
        let (width, height) = self.size;
        let gather = self.pointer.filter(|_| self.still > 1.2);
        for (index, ember) in self.embers.iter_mut().enumerate() {
            ember.vx += self.rng.spread(0.08) * k;
            ember.vy += self.rng.spread(0.08) * k;
            if let Some((px, py)) = gather
                && (ember.x - px).hypot(ember.y - py) < 340.
            {
                // Circle the resting pointer, each at its own distance.
                let angle = self.t * 0.7 + ember.phase;
                let radius = 26. + index as f32 * 5.;
                let (tx, ty) = (px + angle.cos() * radius, py + angle.sin() * radius * 0.7);
                ember.vx += (tx - ember.x) * 0.0025 * k;
                ember.vy += (ty - ember.y) * 0.0025 * k;
            }
            let damping = 0.97f32.powf(k);
            ember.vx *= damping;
            ember.vy *= damping;
            let speed = ember.vx.hypot(ember.vy);
            if speed > 1.6 {
                ember.vx *= 1.6 / speed;
                ember.vy *= 1.6 / speed;
            }
            ember.x += ember.vx * k;
            ember.y += ember.vy * k;
            if ember.x < 10. || ember.x > width - 10. {
                ember.vx = -ember.vx;
                ember.x = ember.x.clamp(10., width - 10.);
            }
            if ember.y < 10. || ember.y > height - 10. {
                ember.vy = -ember.vy;
                ember.y = ember.y.clamp(10., height - 10.);
            }
        }
    }

    fn step_dust(&mut self, k: f32) {
        let moved = self.moved();
        if let Some((px, py)) = self.pointer
            && moved > 3.
            && self.dust.len() < 140
        {
            for _ in 0..((moved / 10.) as usize).clamp(1, 3) {
                let rng = &mut self.rng;
                self.dust.push(Dust {
                    x: px + rng.spread(8.),
                    y: py + rng.spread(8.),
                    vx: rng.spread(0.5),
                    vy: 0.1 + rng.next() * 0.4,
                    age: 0.,
                });
            }
        }
        for dust in &mut self.dust {
            dust.x += dust.vx * k;
            dust.y += dust.vy * k;
            dust.vy += 0.006 * k;
            dust.age += 0.022 * k;
        }
        self.dust.retain(|dust| dust.age < 1.);
    }

    fn step_comets(&mut self, k: f32) {
        let mut arrived = Vec::new();
        for (index, comet) in self.comets.iter_mut().enumerate() {
            comet.at += k / 60. / 0.95;
            let position = comet_position(comet, &self.nodes);
            comet.trail.push(position);
            if comet.trail.len() > 20 {
                comet.trail.remove(0);
            }
            if comet.at >= 1. {
                arrived.push(index);
            }
        }
        for index in arrived.into_iter().rev() {
            let comet = self.comets.remove(index);
            let node = &mut self.nodes[comet.to];
            node.flare = 1.4;
            let (x, y) = (node.x, node.y);
            self.ripples.push(Ripple { x, y, age: 0., color: GOLD });
            for _ in 0..10 {
                let angle = self.rng.next() * std::f32::consts::TAU;
                let speed = 0.6 + self.rng.next() * 1.6;
                self.dust.push(Dust { x, y, vx: angle.cos() * speed, vy: angle.sin() * speed, age: 0. });
            }
        }
    }

    pub(crate) fn set_thinking(&mut self, on: bool) {
        self.think_target = if on { 1. } else { 0. };
    }

    /// A comet from the composer to a star in the upper sky.
    pub(crate) fn tool_call(&mut self) {
        let from = self.composer.unwrap_or((self.size.0 / 2., self.size.1 - 90.));
        let candidates: Vec<usize> = (0..self.nodes.len())
            .filter(|&index| {
                let node = &self.nodes[index];
                node.fade > 0.6 && node.y < self.size.1 * 0.6 && node.x > 0. && node.x < self.size.0
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        let to = candidates[(self.rng.next() * candidates.len() as f32) as usize % candidates.len()];
        self.comets.push(Comet { from, to, at: 0., trail: Vec::new() });
    }

    /// A new constellation, traced star by star from the middle of the sky.
    pub(crate) fn complete(&mut self) {
        let center = self.area.map_or((self.size.0 / 2., self.size.1 * 0.4), |area| {
            (f32::from(area.center().x), f32::from(area.top()) + f32::from(area.size.height) * 0.4)
        });
        let nearest = |nodes: &[Node], point: (f32, f32), skip: &[usize], within: f32| {
            (0..nodes.len())
                .filter(|index| !skip.contains(index) && nodes[*index].fade > 0.6)
                .map(|index| (index, (nodes[index].x - point.0).hypot(nodes[index].y - point.1)))
                .filter(|(_, distance)| *distance < within)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(index, _)| index)
        };
        let Some(first) = nearest(&self.nodes, center, &[], f32::MAX) else {
            return;
        };
        let mut stars = vec![first];
        while stars.len() < 7 {
            let last = &self.nodes[*stars.last().expect("starts with one")];
            match nearest(&self.nodes, (last.x, last.y), &stars, LINK * 1.6) {
                Some(next) => stars.push(next),
                None => break,
            }
        }
        for node in &mut self.nodes {
            node.flare = node.flare.max(0.45);
        }
        self.figure = Some(Figure { stars, age: 0. });
        self.bloom = 1.;
        for _ in 0..3 {
            self.shooting_star();
        }
    }

    /// The links flicker red and a few stars fall out of the sky.
    pub(crate) fn error(&mut self) {
        self.alarm = 1.;
        self.pulses.clear();
        for _ in 0..3 {
            let index = (self.rng.next() * self.nodes.len() as f32) as usize % self.nodes.len().max(1);
            let Some(node) = self.nodes.get(index) else {
                return;
            };
            let (x, y) = (node.x, node.y);
            let streak = Streak {
                x,
                y,
                vx: self.rng.spread(3.),
                vy: -1. - self.rng.next() * 1.5,
                life: 1.,
                falls: true,
                color: ALARM,
                trail: Vec::new(),
            };
            self.streaks.push(streak);
            self.nodes[index] = self.node(0.);
        }
        self.figure = None;
    }
}

fn comet_position(comet: &Comet, nodes: &[Node]) -> (f32, f32) {
    let target = &nodes[comet.to];
    let at = comet.at.min(1.);
    let eased = at * at * (3. - 2. * at);
    let (dx, dy) = (target.x - comet.from.0, target.y - comet.from.1);
    let length = dx.hypot(dy).max(1.);
    // Bowed to one side, like something thrown.
    let bow = (at * std::f32::consts::PI).sin() * length.min(400.) * 0.22;
    (
        comet.from.0 + dx * eased + dy / length * bow,
        comet.from.1 + dy * eased - dx / length * bow,
    )
}
