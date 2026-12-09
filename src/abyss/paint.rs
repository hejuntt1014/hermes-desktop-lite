//! Draws the deep: the whale, far jellyfish and fish, marine snow, kelp,
//! light shafts and the caustic net behind the interface; panel glints and
//! starfish, near jellyfish and fish, bubbles and air pockets, the crab,
//! glowing plankton and ink in front of it.

use std::f32::consts::{PI, TAU};

use gpui::{ContentMask, Corners, Hsla, Window, fill, linear_color_stop, linear_gradient, px};

use super::{
    Crab, CrabState, Fish, Jelly, Kelp, PLANKTON, Sim, caustics, sway, tint,
};
use crate::ambience::{
    Surface, View,
    brush::{self, Bounds, rect},
};

pub(super) fn back(sim: &Sim, _: Bounds, window: &mut Window) {
    if let Some(whale) = &sim.whale {
        whale_shape(sim, whale, window);
    }
    for jelly in sim.jellies.iter().filter(|jelly| !jelly.near) {
        jelly_shape(sim, jelly, 0.5, window);
    }
    for fish in sim.fish.iter().filter(|fish| !fish.near) {
        fish_shape(fish, tint(0.54, 0.4, 0.55, 0.42), false, window);
    }
    for flake in &sim.snow {
        brush::disc(window, flake.x, flake.y, flake.r, tint(0.5, 0.4, 0.9, flake.alpha));
    }
    for kelp in &sim.kelp {
        kelp_shape(sim, kelp, window);
    }
    rays(sim, window);
    if let Some(image) = sim.caustics.image() {
        let columns = (sim.size.0 / caustics::CELL).ceil();
        let rows = (sim.size.1 * caustics::DEPTH / caustics::CELL).ceil();
        let at = rect(0., 0., columns * caustics::CELL, rows * caustics::CELL);
        let _ = window.paint_image(at, at, Corners::default(), image, 0, false);
    }
}

/// Shafts of light from the surface, fanning out and breathing.
fn rays(sim: &Sim, window: &mut Window) {
    let (width, height) = sim.size;
    let lift = 1. + sim.shine * 1.6;
    for (index, start) in [0.12f32, 0.27, 0.41, 0.55, 0.7, 0.86].iter().enumerate() {
        let i = index as f32;
        let breathe = 0.5 + 0.5 * (sim.t * (0.13 + i * 0.03) + i * 1.9).sin();
        let alpha = (0.035 + 0.05 * breathe) * lift;
        let top = width * start + (sim.t * 0.05 + i).sin() * 20.;
        let span = 26. + (i * 7.3).sin().abs() * 44.;
        let fan = (top - width / 2.) * 0.4 + (sim.t * 0.07 + i * 2.).sin() * height * 0.06;
        let length = height * 0.95;
        let outline = [
            (top, -10.),
            (top + span, -10.),
            (top + span * 2.2 + fan, length),
            (top - span * 0.6 + fan, length),
        ];
        brush::shape(
            window,
            &outline,
            linear_gradient(
                180.,
                linear_color_stop(tint(0.5, 0.7, 0.86, alpha.min(0.3)), 0.),
                linear_color_stop(tint(0.5, 0.7, 0.86, 0.), 1.),
            ),
        );
    }
}

pub(super) fn kelp_tip(kelp: &Kelp, t: f32, height: f32) -> (f32, f32) {
    kelp_point(kelp, t, height, 1.)
}

fn kelp_point(kelp: &Kelp, t: f32, height: f32, along: f32) -> (f32, f32) {
    let x = kelp.x + sway(t, kelp.phase, along) * kelp.height * 0.13 + kelp.bend * along.powf(1.5);
    (x, height + 4. - kelp.height * along)
}

/// A ribbon of kelp narrowing to its tip, with a lighter midrib.
fn kelp_shape(sim: &Sim, kelp: &Kelp, window: &mut Window) {
    let height = sim.size.1;
    let steps = 12;
    let spine: Vec<(f32, f32)> =
        (0..=steps).map(|step| kelp_point(kelp, sim.t, height, step as f32 / steps as f32)).collect();
    let mut left = Vec::with_capacity(spine.len());
    let mut right = Vec::with_capacity(spine.len());
    for (index, &(x, y)) in spine.iter().enumerate() {
        let (ax, ay) = spine[index.saturating_sub(1)];
        let (bx, by) = spine[(index + 1).min(steps)];
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx.hypot(dy).max(0.01);
        let along = index as f32 / steps as f32;
        // Ruffled edges, wider in the middle of the blade.
        let half = kelp.width * (1. - along * 0.75) * (0.75 + 0.25 * (along * 9. + kelp.phase).sin().abs());
        let (nx, ny) = (-dy / length * half, dx / length * half);
        left.push((x + nx, y + ny));
        right.push((x - nx, y - ny));
    }
    right.reverse();
    left.extend(right);
    let shade = kelp.shade;
    brush::shape(window, &left, tint(0.42 - shade * 0.06, 0.5, 0.17 + shade * 0.08, 0.82));
    brush::stroke(window, &spine, 1., tint(0.4, 0.55, 0.38, 0.35));
}

fn jelly_shape(sim: &Sim, jelly: &Jelly, strength: f32, window: &mut Window) {
    let squeeze = jelly.squeeze(sim.t);
    let width = jelly.size * (1. - 0.16 * squeeze);
    let height = jelly.size * 0.6 * (1. + 0.14 * squeeze);
    let (x, y) = (jelly.x, jelly.y);
    let lit = strength * (1. + jelly.glow * 0.6);
    let hue = jelly.hue;
    brush::strokes(
        window,
        jelly.tentacles.iter().map(Vec::as_slice),
        if jelly.near { 0.9 } else { 0.7 },
        tint(hue, 0.8, 0.82, (0.38 * lit).min(0.9)),
    );
    // Two frilled arms hanging from the middle.
    for side in [-1f32, 1.] {
        let arm: Vec<(f32, f32)> = (0..=8)
            .map(|step| {
                let along = step as f32 / 8.;
                let wave = (sim.t * 2. + along * 5. + side).sin() * 2.5 * along;
                (x + side * width * 0.08 + wave, y + along * jelly.size * 0.85)
            })
            .collect();
        brush::stroke(window, &arm, if jelly.near { 2.6 } else { 1.6 }, tint(hue, 0.7, 0.8, (0.3 * lit).min(0.8)));
    }
    brush::glow(window, x, y - height * 0.45, width * 0.28, width * 0.6, tint(hue, 0.9, 0.72, ((0.22 + jelly.glow * 0.4) * strength).min(0.8)));
    let mut bell = Vec::with_capacity(28);
    for step in 0..=16 {
        let a = PI + PI * step as f32 / 16.;
        bell.push((x + a.cos() * width / 2., y + a.sin() * height));
    }
    for step in 1..16 {
        let u = 1. - step as f32 / 16.;
        bell.push((x + (u - 0.5) * width, y + (u * PI * 7.).sin().abs() * 2.6));
    }
    brush::shape(
        window,
        &bell,
        linear_gradient(
            180.,
            linear_color_stop(tint(hue, 0.75, 0.8, (0.42 * lit).min(0.85)), 0.),
            linear_color_stop(tint(hue, 0.85, 0.66, (0.16 * lit).min(0.6)), 1.),
        ),
    );
    brush::stroke(window, &bell[..=16], 1., tint(hue, 0.9, 0.9, (0.5 * lit).min(0.95)));
}

/// A small fish facing the way it swims, its tail beating.
fn fish_shape(fish: &Fish, color: Hsla, eye: bool, window: &mut Window) {
    let length = fish.size;
    let half = fish.size * 0.22;
    let angle = fish.vy.atan2(fish.vx);
    let (sin, cos) = angle.sin_cos();
    let wag = fish.phase.sin() * half * 0.8;
    let place = |(lx, ly): (f32, f32)| (fish.x + lx * cos - ly * sin, fish.y + lx * sin + ly * cos);
    let outline = [
        (0.5, 0.),
        (0.32, -0.8),
        (0.05, -1.),
        (-0.25, -0.6),
        (-0.4, -0.18),
        (-0.64, -0.8),
        (-0.55, 0.),
        (-0.64, 0.8),
        (-0.4, 0.18),
        (-0.25, 0.55),
        (0.05, 0.9),
        (0.32, 0.7),
    ]
    .map(|(u, v)| {
        let tail = if u < -0.38 { wag } else { 0. };
        place((u * length, v * half + tail))
    });
    brush::shape(window, &outline, color);
    if eye {
        let (ex, ey) = place((length * 0.32, -half * 0.25));
        brush::disc(window, ex, ey, 0.9, tint(0.6, 0.5, 0.12, 0.9));
        let shine = [place((length * 0.3, -half * 0.05)), place((-length * 0.3, -half * 0.05))];
        brush::stroke(window, &shine, 0.8, tint(0.5, 0.7, 0.92, 0.55));
    }
}

/// A great dark shape with a line of lights along its side.
fn whale_shape(sim: &Sim, whale: &super::Whale, window: &mut Window) {
    let length = whale.length;
    let thick = length * 0.2;
    let t = sim.t;
    let offset = |s: f32| (t * 1.1 - s * 3.2).sin() * thick * 0.18 * (1. - s).powi(2);
    let half = |s: f32| thick * 0.5 * (PI * s.powf(0.85)).sin().max(0.).powf(0.9) + thick * 0.03;
    let place = |(lx, ly): (f32, f32)| (whale.x + lx * whale.dir, whale.y + ly);
    let along = |s: f32| -length / 2. + s * length;
    let steps = 24;
    let mut body = Vec::with_capacity(steps * 2 + 2);
    for step in 0..=steps {
        let s = 0.1 + 0.9 * step as f32 / steps as f32;
        body.push(place((along(s), offset(s) - half(s))));
    }
    for step in (0..=steps).rev() {
        let s = 0.1 + 0.9 * step as f32 / steps as f32;
        body.push(place((along(s), offset(s) + half(s) * 0.8)));
    }
    let color = tint(0.58, 0.55, 0.07, 0.42);
    brush::shape(window, &body, color);
    let root = along(0.1);
    let flap = (t * 1.1 - 0.3).sin() * thick * 0.3 + offset(0.1);
    let flukes = [
        (root + length * 0.02, flap - thick * 0.08),
        (root - length * 0.11, flap - thick * 0.55),
        (root - length * 0.06, flap),
        (root - length * 0.11, flap + thick * 0.55),
        (root + length * 0.02, flap + thick * 0.08),
    ]
    .map(place);
    brush::shape(window, &flukes, color);
    let s = 0.66;
    let base = offset(s) + half(s) * 0.8;
    let fin = [
        (along(s), base - 2.),
        (along(s) - length * 0.11, base + thick * 0.5),
        (along(s) - length * 0.05, base - 2.),
    ]
    .map(place);
    brush::shape(window, &fin, color);
    for light in 0..16 {
        let s = 0.2 + 0.7 * light as f32 / 15.;
        let (x, y) = place((along(s), offset(s) - half(s) * 0.05));
        let twinkle = 0.5 + 0.5 * (t * 2. + light as f32 * 0.9).sin();
        brush::glow(window, x, y, 1.6, 5., PLANKTON.opacity(0.35 + 0.3 * twinkle));
    }
    let (ex, ey) = place((along(0.88), offset(0.88) - half(0.88) * 0.15));
    brush::glow(window, ex, ey, 2., 6., PLANKTON.opacity(0.7));
}

pub(super) fn front(sim: &Sim, view: &View, window: &mut Window) {
    panels(sim, view, window);
    for jelly in sim.jellies.iter().filter(|jelly| jelly.near) {
        jelly_shape(sim, jelly, 1., window);
    }
    for fish in sim.fish.iter().filter(|fish| fish.near) {
        let color = tint(0.55, 0.32, 0.7 + fish.shade * 0.12, 0.8);
        fish_shape(fish, color, true, window);
    }
    for bubble in &sim.bubbles {
        bubble_shape(window, bubble.x, bubble.y, bubble.r);
    }
    pockets(sim, view, window);
    crab(sim, view, window);
    for speck in sim.specks.iter().filter(|speck| speck.light > 0.03) {
        brush::glow(window, speck.x, speck.y, 1.8, 6., PLANKTON.opacity(speck.light * 0.55));
        brush::disc(window, speck.x, speck.y, 0.8, tint(0.47, 1., 0.86, speck.light));
    }
    for spark in &sim.sparks {
        brush::glow(window, spark.x, spark.y, 1.6, 5., PLANKTON.opacity(spark.life * 0.6));
        brush::disc(window, spark.x, spark.y, 0.7, tint(0.47, 1., 0.9, spark.life));
    }
    for puff in &sim.ink {
        brush::glow(window, puff.x, puff.y, puff.r, puff.r * 1.1, tint(0.72, 0.4, 0.05, puff.alpha));
    }
    if let Some((x, y)) = sim.pointer {
        brush::glow(window, x, y, 14., 50., PLANKTON.opacity(0.07));
    }
}

fn bubble_shape(window: &mut Window, x: f32, y: f32, r: f32) {
    if r < 1.8 {
        brush::disc(window, x, y, r, tint(0.5, 0.6, 0.92, 0.55));
        return;
    }
    brush::disc(window, x, y, r, tint(0.5, 0.6, 0.85, 0.08));
    brush::ring(window, x, y, r, 1., tint(0.52, 0.55, 0.92, 0.65));
    brush::disc(window, x - r * 0.35, y - r * 0.38, r * 0.28, tint(0., 0., 1., 0.85));
}

/// Air caught under the panels: flattened against the underside.
fn pockets(sim: &Sim, view: &View, window: &mut Window) {
    for pocket in &sim.pockets {
        let Some(ceiling) = sim.ceilings.iter().find(|ceiling| ceiling.surface == pocket.surface) else {
            continue;
        };
        let mask = match pocket.surface {
            Surface::Message(_) => view.area.map(|area| ContentMask { bounds: area }),
            _ => None,
        };
        let r = pocket.r;
        let x = ceiling.left + pocket.x;
        let top = ceiling.bottom - 0.5;
        // It wobbles as it slides.
        let wobble = 1. + (sim.t * 3. + pocket.x * 0.1).sin() * 0.06;
        let (width, height) = (r * 2.5 * wobble, r * 1.5 / wobble);
        window.with_content_mask(mask, |window| {
            window.paint_quad(
                fill(rect(x - width / 2., top, width, height), tint(0.5, 0.6, 0.88, 0.16))
                    .corner_radii(px(height / 2.))
                    .border_widths(px(1.))
                    .border_color(tint(0.52, 0.5, 0.95, 0.7)),
            );
            brush::disc(window, x - width * 0.2, top + height * 0.62, r * 0.22, tint(0., 0., 1., 0.75));
        });
    }
}

/// Light running along the top of each panel, and a starfish on its corner.
fn panels(sim: &Sim, view: &View, window: &mut Window) {
    for (index, (surface, bounds)) in view.framed.iter().enumerate() {
        let mask = match surface {
            Surface::Message(_) => match view.area {
                Some(area) if area.intersects(bounds) => Some(ContentMask { bounds: area }),
                _ => continue,
            },
            _ => None,
        };
        let (left, top, right) = (f32::from(bounds.left()), f32::from(bounds.top()), f32::from(bounds.right()));
        let width = right - left;
        let seed = match surface {
            Surface::Message(row) => *row as f32 * 131.,
            _ => index as f32 * 57.,
        };
        let run = (sim.t * 70. + seed).rem_euclid(width + 260.) - 130.;
        let (inset, size) = match surface {
            Surface::Message(_) => (5., 7.),
            _ => (7., 9.),
        };
        window.with_content_mask(mask, |window| {
            let x = left + run;
            let from = (x - 34.).max(left + 16.);
            let to = (x + 34.).min(right - 16.);
            if to > from {
                brush::stroke(window, &[(from, top + 0.6), (to, top + 0.6)], 1.3, tint(0.5, 0.6, 0.92, 0.55));
                if x > left + 16. && x < right - 16. {
                    brush::glow(window, x, top + 0.5, 3., 10., tint(0.5, 0.8, 0.85, 0.4));
                }
            }
            starfish(window, right - inset, top + inset, size, -0.3 + (sim.t * 0.6 + seed).sin() * 0.08);
        });
    }
}

fn starfish(window: &mut Window, x: f32, y: f32, size: f32, angle: f32) {
    let outline: Vec<(f32, f32)> = (0..10)
        .map(|step| {
            let a = angle - PI / 2. + step as f32 * TAU / 10.;
            let r = if step % 2 == 0 { size } else { size * 0.45 };
            (x + a.cos() * r, y + a.sin() * r)
        })
        .collect();
    brush::shape(window, &outline, tint(0.03, 0.78, 0.62, 0.95));
    for arm in 0..5 {
        let a = angle - PI / 2. + arm as f32 * TAU / 5.;
        brush::disc(window, x + a.cos() * size * 0.5, y + a.sin() * size * 0.5, 0.9, tint(0.1, 0.9, 0.86, 0.9));
    }
    brush::disc(window, x, y, size * 0.2, tint(0.06, 0.85, 0.75, 0.95));
}

/// The hermit crab: legs, claws and eyes out of a spiral shell, unless it
/// is hiding.
fn crab(sim: &Sim, view: &View, window: &mut Window) {
    let crab: &Crab = &sim.crab;
    if matches!(crab.state, CrabState::Away(_)) {
        return;
    }
    let mask = match crab.on {
        Some(Surface::Message(_)) => view.area.map(|area| ContentMask { bounds: area }),
        _ => None,
    };
    window.with_content_mask(mask, |window| crab_shape(sim, crab, window));
}

fn crab_shape(sim: &Sim, crab: &Crab, window: &mut Window) {
    let (x, y, f) = (crab.x, crab.y, crab.facing);
    let hiding = matches!(crab.state, CrabState::Hiding(_));
    let red = tint(0.02, 0.72, 0.55, 0.97);
    let dark = tint(0.02, 0.6, 0.32, 0.95);
    if !hiding {
        let mut legs = Vec::new();
        for leg in 0..4 {
            let i = leg as f32;
            let lift = (crab.stride * 4. + i * 1.6).sin().max(0.) * 2.;
            let hip = (x + f * (1. + i * 1.6) - 2., y - 4.);
            let knee = (hip.0 + f * 2.5 + (i - 1.5) * 1.2, y - 6. - lift);
            let foot = (knee.0 + f * 1.5 + (i - 1.5) * 1.5, y - lift * 0.5);
            legs.push([hip, knee, foot]);
        }
        brush::strokes(window, legs.iter().map(|leg| &leg[..]), 1.1, dark);
        brush::disc(window, x + f * 4., y - 5., 3.6, red);
        let open = if crab.snip > 0. { 0.2 + (sim.t * 18.).sin().abs() * 0.55 } else { 0.25 };
        for (dy, size) in [(-6.5, 2.8), (-3.6, 2.1)] {
            let (cx, cy) = (x + f * 9., y + dy);
            brush::disc(window, cx, cy, size, red);
            let tip = |a: f32| (cx + f * a.cos() * size * 1.5, cy + a.sin() * size * 1.5);
            brush::strokes(window, [&[(cx, cy), tip(-open)][..], &[(cx, cy), tip(open)][..]], 1.2, red);
        }
        let stalks = [[(x + f * 5., y - 7.), (x + f * 5.5, y - 12.5)], [(x + f * 7., y - 7.), (x + f * 8.2, y - 12.)]];
        brush::strokes(window, stalks.iter().map(|stalk| &stalk[..]), 0.9, dark);
        for [_, top] in stalks {
            brush::disc(window, top.0, top.1, 1.2, tint(0.6, 0.3, 0.1, 1.));
            brush::disc(window, top.0 + 0.4, top.1 - 0.4, 0.4, tint(0., 0., 1., 1.));
        }
    }
    let wobble = if hiding { (sim.t * 9.).sin() * 0.6 } else { 0. };
    let (cx, cy) = (x - f * 2. + wobble, y - if hiding { 7. } else { 9. });
    let shell = tint(0.08, 0.6, 0.76, 1.);
    brush::shape(window, &[(cx - f * 4., cy - 4.), (cx - f * 11., cy - 8.), (cx - f * 6., cy + 3.)], shell);
    brush::disc(window, cx, cy, 7.5, shell);
    let spiral: Vec<(f32, f32)> = (0..30)
        .map(|step| {
            let a = step as f32 * 0.42;
            let r = 6.6 * (1. - step as f32 / 30.);
            (cx + a.cos() * r * f, cy + a.sin() * r)
        })
        .collect();
    brush::stroke(window, &spiral, 1.1, tint(0.06, 0.55, 0.45, 0.85));
    brush::disc(window, cx - f * 2.6, cy - 3.2, 1.6, tint(0., 0., 1., 0.6));
}
