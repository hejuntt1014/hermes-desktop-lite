//! Draws 小克's sky: soft nebulae and far stars, the links and their signals
//! behind the interface; star-chart brackets on the panels, comets,
//! fireflies and dust in front of it.

use std::f32::consts::{PI, TAU};

use gpui::{ContentMask, Hsla, Window};

use super::{ALARM, EMBER, GOLD, REACH, STARLIGHT, Sim, comet_position, tint};
use crate::ambience::{
    BUBBLE_CORNERS, PANEL_CORNERS, Surface, View,
    brush::{self, Bounds},
};

fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    Hsla {
        h: a.h + (b.h - a.h) * amount,
        s: a.s + (b.s - a.s) * amount,
        l: a.l + (b.l - a.l) * amount,
        a: a.a + (b.a - a.a) * amount,
    }
}

pub(super) fn back(sim: &Sim, window: &mut Window) {
    nebulae(sim, window);
    stars(sim, window);
    links(sim, window);
    for node in &sim.nodes {
        let twinkle = 0.8 + 0.2 * (sim.t * 1.3 + node.phase).sin();
        let flare = node.flare.min(1.2);
        let glow_color = mix(GOLD, ALARM, sim.alarm).opacity((0.22 + flare * 0.45) * node.fade);
        brush::glow(window, node.x, node.y, node.r * 1.8 + flare * 5., 5. + flare * 10., glow_color);
        brush::disc(window, node.x, node.y, node.r * (1. + flare * 0.5), STARLIGHT.opacity(0.92 * twinkle * node.fade));
    }
    for pulse in &sim.pulses {
        let (a, b) = (&sim.nodes[pulse.from], &sim.nodes[pulse.to]);
        let (x, y) = (a.x + (b.x - a.x) * pulse.at, a.y + (b.y - a.y) * pulse.at);
        brush::glow(window, x, y, 2.4, 7., EMBER.opacity(0.75));
        brush::disc(window, x, y, 1.3, tint(0.11, 1., 0.88, 0.95));
    }
    for streak in &sim.streaks {
        trail(window, &streak.trail, (streak.x, streak.y), streak.color, streak.life);
    }
}

/// Large soft clouds of colour drifting slowly, brighter after a finished turn.
fn nebulae(sim: &Sim, window: &mut Window) {
    let (width, height) = sim.size;
    let t = sim.t;
    let reach = width.max(height);
    let lift = 1. + sim.bloom * 1.2;
    for (x, y, r, color) in [
        (0.24 + 0.06 * (t * 0.031).sin(), 0.3 + 0.05 * (t * 0.043).cos(), 0.3, tint(0.03, 0.55, 0.45, 0.07)),
        (0.76 + 0.05 * (t * 0.027 + 2.).sin(), 0.55 + 0.06 * (t * 0.037).sin(), 0.26, tint(0.74, 0.45, 0.5, 0.08)),
        (0.5 + 0.1 * (t * 0.019).sin(), 1.02, 0.42, tint(0.07, 0.7, 0.5, 0.07)),
    ] {
        brush::glow(window, width * x, height * y, reach * r * 0.6, reach * r, color.opacity(color.a * lift));
    }
}

fn stars(sim: &Sim, window: &mut Window) {
    let (ox, oy) = sim.parallax;
    for star in &sim.stars {
        let twinkle = 0.55 + 0.45 * (sim.t * star.rate + star.phase).sin();
        let (x, y) = (star.x + ox * star.depth, star.y + oy * star.depth);
        let color = STARLIGHT.opacity(star.alpha * twinkle);
        if star.r > 1.1 {
            brush::glow(window, x, y, star.r, star.r * 3., color.opacity(color.a * 0.5));
        }
        brush::disc(window, x, y, star.r, color);
    }
}

/// The links in three strengths, one path each, and the pointer's own links.
fn links(sim: &Sim, window: &mut Window) {
    let flicker = if sim.alarm > 0. {
        1. - sim.alarm * 0.7 * (0.5 + 0.5 * (sim.t * 37.).sin()).powi(2)
    } else {
        1.
    };
    let color = mix(GOLD, ALARM, sim.alarm);
    let lift = (1. + sim.think * 0.7 + sim.bloom * 0.6) * flicker;
    let mut tiers: [Vec<[(f32, f32); 2]>; 3] = Default::default();
    for &(a, b, strength) in &sim.edges {
        let (a, b) = (&sim.nodes[a], &sim.nodes[b]);
        let tier = ((strength * 3.) as usize).min(2);
        tiers[tier].push([(a.x, a.y), (b.x, b.y)]);
    }
    for (tier, lines) in tiers.iter().enumerate() {
        let alpha = [0.12, 0.24, 0.38][tier] * lift;
        brush::strokes(window, lines.iter().map(|line| &line[..]), 0.8, color.opacity(alpha.min(0.8)));
    }
    let Some((px, py)) = sim.pointer else {
        return;
    };
    let mut near: Vec<[(f32, f32); 2]> = Vec::new();
    for node in &sim.nodes {
        let distance = (node.x - px).hypot(node.y - py);
        if distance < REACH && distance > 6. {
            near.push([(px, py), (node.x, node.y)]);
        }
    }
    brush::strokes(window, near.iter().map(|line| &line[..]), 0.7, STARLIGHT.opacity(0.16 * flicker));
}

/// A finished turn's constellation, drawn link by link, then fading.
fn figure(sim: &Sim, window: &mut Window) {
    let Some(figure) = &sim.figure else {
        return;
    };
    let fade = if figure.age < 6. { 1. } else { (1. - (figure.age - 6.) / 2.).max(0.) };
    let drawn = figure.age * 2.6;
    let points: Vec<(f32, f32)> = figure.stars.iter().map(|&index| (sim.nodes[index].x, sim.nodes[index].y)).collect();
    let mut line = vec![points[0]];
    for (index, pair) in points.windows(2).enumerate() {
        let part = (drawn - index as f32).clamp(0., 1.);
        if part <= 0. {
            break;
        }
        line.push((pair[0].0 + (pair[1].0 - pair[0].0) * part, pair[0].1 + (pair[1].1 - pair[0].1) * part));
    }
    brush::stroke(window, &line, 4., GOLD.opacity(0.12 * fade));
    brush::stroke(window, &line, 1.3, tint(0.11, 0.9, 0.8, 0.7 * fade));
    for (index, &(x, y)) in points.iter().enumerate() {
        let lit = (drawn - index as f32 + 1.).clamp(0., 1.) * fade;
        brush::ring(window, x, y, 6. + (sim.t * 2. + index as f32).sin(), 1., GOLD.opacity(0.6 * lit));
        brush::glow(window, x, y, 4., 12., EMBER.opacity(0.5 * lit));
    }
}

/// A head with a tail of fading segments behind it.
fn trail(window: &mut Window, points: &[(f32, f32)], head: (f32, f32), color: Hsla, life: f32) {
    if points.is_empty() {
        return;
    }
    let mut all = points.to_vec();
    all.push(head);
    let count = all.len();
    for quarter in 0..4 {
        let start = count * quarter / 4;
        let end = (count * (quarter + 1) / 4 + 1).min(count);
        if end - start < 2 {
            continue;
        }
        let strength = (quarter + 1) as f32 / 4.;
        brush::stroke(window, &all[start..end], 0.5 + strength * 1.2, color.opacity(strength * strength * life * 0.85));
    }
    brush::glow(window, head.0, head.1, 2.2, 7., color.opacity(0.8 * life));
    brush::disc(window, head.0, head.1, 1.4, tint(0., 0., 1., life));
}

pub(super) fn front(sim: &Sim, view: &View, window: &mut Window) {
    frames(sim, view, window);
    // Over the panels: it is the moment the turn finished, and brief.
    figure(sim, window);
    for comet in &sim.comets {
        let head = comet_position(comet, &sim.nodes);
        trail(window, &comet.trail, head, EMBER, 1.);
        brush::glow(window, head.0, head.1, 5., 16., EMBER.opacity(0.45));
    }
    for ripple in &sim.ripples {
        let left = 1. - ripple.age;
        brush::ring(window, ripple.x, ripple.y, 4. + ripple.age * 48., 1.2, ripple.color.opacity(left * left * 0.7));
    }
    for dust in &sim.dust {
        let left = 1. - dust.age;
        brush::disc(window, dust.x, dust.y, 0.4 + left, tint(0.11, 0.95, 0.78, left * 0.85));
    }
    for ember in &sim.embers {
        let blink = (0.5 + 0.5 * (sim.t * ember.rate + ember.phase).sin()).powi(3);
        let alpha = 0.25 + 0.75 * blink;
        brush::glow(window, ember.x, ember.y, 2.6, 9., EMBER.opacity(0.45 * alpha));
        brush::disc(window, ember.x, ember.y, 1.2, tint(0.11, 1., 0.84, alpha));
    }
    if let Some((x, y)) = sim.pointer {
        brush::glow(window, x, y, 18., 70., EMBER.opacity(0.06));
    }
}

/// Star-chart marks: a fine arc hugging each rounded corner, carried a
/// little along both edges, and a small turning star on the top right one.
fn frames(sim: &Sim, view: &View, window: &mut Window) {
    for (surface, bounds) in &view.framed {
        let mask = match surface {
            Surface::Message(_) => match view.area {
                Some(area) if area.intersects(bounds) => Some(ContentMask { bounds: area }),
                _ => continue,
            },
            _ => None,
        };
        let corners = match surface {
            Surface::Message(_) => BUBBLE_CORNERS,
            _ => PANEL_CORNERS,
        };
        window.with_content_mask(mask, |window| frame(sim, *bounds, corners, window));
    }
}

fn frame(sim: &Sim, bounds: Bounds, corners: [f32; 4], window: &mut Window) {
    let (left, top) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let (right, bottom) = (f32::from(bounds.right()), f32::from(bounds.bottom()));
    let limit = (right - left).min(bottom - top) / 2.;
    let gap = 4.;
    // Corner centres and the angle each corner's arc starts at.
    let spots = [
        (left, top, 0usize, PI),
        (right, top, 1, PI * 1.5),
        (right, bottom, 2, 0.),
        (left, bottom, 3, PI * 0.5),
    ];
    let mut lines: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut star = (right, top);
    for (x, y, index, start) in spots {
        let r = corners[index].min(limit);
        let (cx, cy) = (
            if x == left { x + r } else { x - r },
            if y == top { y + r } else { y - r },
        );
        let reach = r + gap;
        let mut arc = Vec::new();
        let tail = 7.;
        let (sa, ea) = (start, start + PI / 2.);
        // A short straight run before the arc, along the edge it leaves.
        arc.push((cx + sa.cos() * reach - sa.sin() * -tail, cy + sa.sin() * reach + sa.cos() * -tail));
        for step in 0..=8 {
            let a = sa + (ea - sa) * step as f32 / 8.;
            arc.push((cx + a.cos() * reach, cy + a.sin() * reach));
        }
        arc.push((cx + ea.cos() * reach - ea.sin() * tail, cy + ea.sin() * reach + ea.cos() * tail));
        if index == 1 {
            let a = start + PI / 4.;
            star = (cx + a.cos() * reach, cy + a.sin() * reach);
        }
        lines.push(arc);
    }
    let breathe = 0.75 + 0.25 * (sim.t * 0.9 + top * 0.01).sin();
    brush::strokes(window, lines.iter().map(Vec::as_slice), 1., GOLD.opacity(0.42 * breathe));
    asterisk(window, star.0, star.1, 5.5, sim.t * 0.25 + left * 0.01, breathe);
}

/// An eight-rayed star, long and short rays in turn.
fn asterisk(window: &mut Window, x: f32, y: f32, size: f32, angle: f32, strength: f32) {
    brush::glow(window, x, y, size * 0.5, size * 1.6, EMBER.opacity(0.5 * strength));
    let mut rays = Vec::new();
    for ray in 0..8 {
        let a = angle + ray as f32 * TAU / 8.;
        let length = if ray % 2 == 0 { size } else { size * 0.55 };
        rays.push([(x, y), (x + a.cos() * length, y + a.sin() * length)]);
    }
    brush::strokes(window, rays.iter().map(|ray| &ray[..]), 1.1, tint(0.1, 0.9, 0.82, 0.95));
    brush::disc(window, x, y, 1.3, tint(0.12, 1., 0.95, 1.));
}
