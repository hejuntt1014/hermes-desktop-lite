//! Draws the seasonal weather: soft lights, beams and the sun with quads,
//! paths and blurred shadows; every mote as tinted SVG masks, turned and
//! squashed by a transformation so a leaf can tumble.

use std::f32::consts::TAU;

use gpui::{
    App, BoxShadow, ContentMask, Corners, Hsla, PathBuilder, Pixels, TransformationMatrix, Window,
    fill, linear_color_stop, linear_gradient, point, px, radians, size,
};

use super::{Body, FAR, Ink, Layer, Rest, Sim, WHITE, shapes, shapes::Shape};
use super::spec::Motion;
use crate::ambience::{Surface, View};

type Bounds = gpui::Bounds<Pixels>;

fn square(x: f32, y: f32, r: f32) -> Bounds {
    Bounds::new(point(px(x - r), px(y - r)), size(px(r * 2.), px(r * 2.)))
}

/// A blurred disc: a drop shadow with nothing on top of it.
fn glow(window: &mut Window, x: f32, y: f32, r: f32, blur: f32, color: Hsla) {
    window.paint_drop_shadows(
        square(x, y, r),
        Corners::all(px(r)),
        &[BoxShadow {
            color,
            offset: point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(0.),
            inset: false,
        }],
    );
}

/// One shape, `size` across, centered on `(x, y)`, turned by `angle` and
/// squashed sideways by `squash` (negative shows its back).
#[allow(clippy::too_many_arguments)]
fn sprite(window: &mut Window, cx: &App, ink: &Ink, x: f32, y: f32, extent: f32, angle: f32, squash: f32, color: Hsla) {
    if color.a <= 0.01 || extent < 1. {
        return;
    }
    // Small motes come from a half-size raster, which stays crisp when shrunk.
    let base = if extent <= shapes::BOX * 0.45 { shapes::BOX / 2. } else { shapes::BOX };
    let scale = extent / base;
    let sf = window.scale_factor();
    // GPUI snaps the sprite's box to whole device pixels; the fraction moves
    // in the transformation instead, so slow motes glide rather than step.
    let left = ((x - base / 2.) * sf).round() / sf;
    let top = ((y - base / 2.) * sf).round() / sf;
    let center = point(px(left + base / 2.), px(top + base / 2.));
    let offset = point(px(x - base / 2. - left), px(y - base / 2. - top));
    let matrix = TransformationMatrix::unit()
        .translate((center + offset).scale(sf))
        .rotate(radians(angle))
        .scale(size(scale * squash, scale))
        .translate(point(-center.x, -center.y).scale(sf));
    let bounds = Bounds::new(point(px(left), px(top)), size(px(base), px(base)));
    let (key, svg) = match ink {
        Ink::Shape(shape) => shape.source(),
        Ink::Path(key, svg) => (key.clone(), &svg[..]),
        Ink::Image(_) => return,
    };
    let _ = window.paint_svg(bounds, key, Some(svg), matrix, color, cx);
}

fn layers(window: &mut Window, cx: &App, layers: &[Layer], x: f32, y: f32, extent: f32, angle: f32, squash: f32, alpha: f32) {
    for layer in layers {
        let extent = extent * layer.grow;
        match &layer.ink {
            Ink::Image(picture) => picture.paint(window, x, y, extent, angle, squash, layer.color.a * alpha),
            ink => sprite(window, cx, ink, x, y, extent, angle, squash, layer.color.opacity(alpha)),
        }
    }
}

fn body(window: &mut Window, cx: &App, sim: &Sim, body: &Body, dim: f32) {
    let mote = sim.recipe.mote(body.kind);
    let mut alpha = body.fade * dim;
    if body.extra || mote.motion == Motion::Wander {
        alpha *= (body.life / 1.2).clamp(0., 1.);
    }
    let squash = match body.rest {
        Rest::On { .. } => 0.92,
        Rest::Air if mote.tumble => {
            let c = body.flip.cos();
            c.signum() * c.abs().max(0.14)
        }
        Rest::Air => 1.,
    };
    // A leaf seen from behind is a little darker.
    let alpha = if squash < 0. { alpha * 0.85 } else { alpha };
    // Lying down, a mote keeps a lean of its own but never stands on end.
    let angle = match body.rest {
        Rest::On { .. } => body.angle.sin() * 0.6,
        Rest::Air => body.angle,
    };
    if let Some(halo) = mote.halo {
        let breathe = 0.6 + 0.4 * (sim.t * body.sway_rate * 1.7 + body.phase).sin();
        glow(window, body.x, body.y, body.size * 0.45, body.size * 0.9, halo.opacity(halo.a * alpha * breathe));
    }
    layers(window, cx, &mote.layers, body.x, body.y, body.size, angle, squash, alpha);
}

pub(super) fn back(sim: &Sim, window: &mut Window, cx: &App) {
    if sim.recipe.sun {
        sun(sim, window);
    }
    if let Some(color) = sim.recipe.beams {
        beams(sim, color, window);
    }
    lights(sim, window, cx);
    for mote in sim.bodies.iter().filter(|body| body.z < FAR) {
        body(window, cx, sim, mote, 0.55 + mote.z * 0.4);
    }
}

fn sun(sim: &Sim, window: &mut Window) {
    let breathe = 1. + 0.04 * (sim.t * 0.5).sin();
    glow(window, 40., 30., 150. * breathe, 170., Hsla { h: 0.13, s: 1., l: 0.93, a: 0.55 });
    glow(window, 40., 30., 46., 50., Hsla { h: 0.14, s: 1., l: 0.97, a: 0.85 });
    // A faint flare running down from the sun.
    for (step, r, a) in [(0.18, 16., 0.16), (0.3, 9., 0.2), (0.42, 26., 0.1)] {
        let (x, y) = (40. + sim.size.0 * step, 30. + sim.size.1 * step * 0.8);
        glow(window, x, y, r, r * 0.8, Hsla { h: 0.5, s: 0.9, l: 0.92, a });
    }
}

/// Slanted shafts of light from the upper left, slowly breathing.
fn beams(sim: &Sim, color: Hsla, window: &mut Window) {
    let (width, height) = sim.size;
    let length = (width.hypot(height)) * 0.9;
    let angle: f32 = 0.62;
    let (dx, dy) = (angle.cos() * length, angle.sin() * length);
    for (index, (start, span)) in [(-0.05f32, 0.07f32), (0.12, 0.04), (0.24, 0.09), (0.42, 0.05)].iter().enumerate() {
        let breathe = 0.55 + 0.45 * (sim.t * (0.17 + index as f32 * 0.05) + index as f32 * 1.7).sin();
        let shimmer = 1. + sim.flash * 1.5;
        let x0 = width * start;
        let w = width * span;
        let mut beam = PathBuilder::fill();
        beam.move_to(point(px(x0), px(-10.)));
        beam.line_to(point(px(x0 + w), px(-10.)));
        beam.line_to(point(px(x0 + w + dx), px(dy)));
        beam.line_to(point(px(x0 + dx - w * 0.6), px(dy)));
        beam.close();
        if let Ok(path) = beam.build() {
            window.paint_path(
                path,
                linear_gradient(
                    150.,
                    linear_color_stop(color.opacity(breathe * shimmer), 0.),
                    linear_color_stop(color.opacity(0.), 0.85),
                ),
            );
        }
    }
}

fn lights(sim: &Sim, window: &mut Window, cx: &App) {
    let glow_on = sim.recipe.glow.sparkle;
    for light in &sim.lights {
        let twinkle = 0.5 + 0.5 * (sim.t * light.rate + light.phase).sin();
        if glow_on {
            let shine = twinkle * twinkle;
            sprite(window, cx, &Ink::Shape(Shape::Sparkle), light.x, light.y, light.size * (0.6 + shine), sim.t * 0.2 + light.phase, 1., light.color.opacity(shine));
        } else {
            let alpha = 0.4 + 0.6 * twinkle;
            glow(window, light.x, light.y, light.size, light.size * 1.6, light.color.opacity(alpha));
        }
    }
}

pub(super) fn front(sim: &Sim, view: &View, window: &mut Window, cx: &App) {
    corners(sim, view, window, cx);
    for mote in sim.bodies.iter().filter(|body| body.z >= FAR) {
        body(window, cx, sim, mote, 1.);
    }
    pops(sim, window, cx);
    rain(sim, window);
    if sim.flash > 0. {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(sim.size.0), px(sim.size.1)));
        window.paint_quad(fill(bounds, WHITE.opacity(sim.flash * sim.flash * 0.16)));
    }
}

/// The season's mark stuck on each framed panel's upper right corner, over
/// the rim where it covers none of the panel's buttons.
fn corners(sim: &Sim, view: &View, window: &mut Window, cx: &App) {
    for (surface, bounds) in &view.framed {
        let (inset, extent) = match surface {
            Surface::Message(_) => (5., 16.),
            _ => (7., 20.),
        };
        let x = f32::from(bounds.right()) - inset;
        let y = f32::from(bounds.top()) + inset;
        let mask = match surface {
            Surface::Message(_) => match view.area {
                Some(area) if area.contains(&point(px(x), px(y))) => Some(ContentMask { bounds: area }),
                _ => continue,
            },
            _ => None,
        };
        let sway = (sim.t * 0.8 + f32::from(bounds.top()) * 0.01).sin() * 0.12;
        window.with_content_mask(mask, |window| {
            layers(window, cx, &sim.recipe.corner, x, y, extent, -0.35 + sway, 1., 0.85);
        });
    }
}

fn pops(sim: &Sim, window: &mut Window, cx: &App) {
    for pop in &sim.pops {
        let left = 1. - pop.age;
        match pop.sparkle {
            Some(color) => {
                let extent = pop.size * (0.4 + left * 0.8);
                sprite(window, cx, &Ink::Shape(Shape::Sparkle), pop.x, pop.y, extent, pop.age * TAU * 0.25, 1., color.opacity(left));
            }
            None => {
                let extent = pop.size * (1. + pop.age * 0.7);
                sprite(window, cx, &Ink::Shape(Shape::Ring), pop.x, pop.y, extent, 0., 1., WHITE.opacity(left * left * 0.85));
            }
        }
    }
}

fn rain(sim: &Sim, window: &mut Window) {
    let color = sim.recipe.rain;
    for drop in &sim.drops {
        let bounds = Bounds::new(point(px(drop.x), px(drop.y - drop.length)), size(px(1.2), px(drop.length)));
        window.paint_quad(fill(bounds, color));
    }
}
