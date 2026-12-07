//! Draws the winter scene with GPUI's primitives: quads for discs and aurora
//! columns, blurred drop shadows for soft flakes and glows, paths for snow
//! caps, icicles, crystals and cracks, and one sprite for the frost.

use std::f32::consts::{PI, TAU};

use gpui::{
    BoxShadow, Corners, Hsla, PathBuilder, Pixels, Window, fill, hsla, linear_color_stop,
    linear_gradient, point, px, size,
};

use super::{BitKind, COLUMN, Ground, Kind, Sim};

type Bounds = gpui::Bounds<Pixels>;

fn snow(alpha: f32) -> Hsla {
    hsla(0.6, 0.6, 0.97, alpha)
}

fn square(x: f32, y: f32, r: f32) -> Bounds {
    Bounds::new(point(px(x - r), px(y - r)), size(px(r * 2.), px(r * 2.)))
}

fn disc(window: &mut Window, x: f32, y: f32, r: f32, color: Hsla) {
    window.paint_quad(fill(square(x, y, r), color).corner_radii(px(r)));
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

fn bar(window: &mut Window, x: f32, y: f32, width: f32, height: f32, color: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
        color,
    ));
}

pub(super) fn back(sim: &Sim, _: Bounds, window: &mut Window) {
    aurora(sim, window);
    for flake in &sim.far {
        disc(window, flake.x, flake.y, flake.r, snow(flake.alpha));
    }
}

/// Curtains of light: columns whose top, length and brightness drift with
/// slow waves, brightest where a finished turn's wave is passing.
fn aurora(sim: &Sim, window: &mut Window) {
    let (width, height) = sim.size;
    let t = sim.t;
    for pass in 0..2 {
        let offset = pass as f32 * 2.1;
        let base = if pass == 0 { 0.08 } else { 0.05 } + sim.aurora * if pass == 0 { 0.9 } else { 0.5 };
        let mut x = 0.;
        while x < width {
            let u = x / width;
            let top = height * (0.05 + pass as f32 * 0.07)
                + 44. * (u * 4.6 + t * 0.11 + offset).sin()
                + 22. * (u * 12.7 - t * 0.19 + offset).sin();
            let length = (140. + 80. * (u * 3.1 - t * 0.08 + 1. + offset).sin() + 45. * (u * 9.3 + t * 0.16).sin())
                * (1. + sim.aurora * 0.4);
            let mut alpha = base * (0.5 + 0.5 * (u * 19. + t * 0.55 + offset).sin() * (u * 6.7 - t * 0.31).sin());
            if let Some(wave) = sim.wave {
                alpha += 1.1 * (-(u - wave).powi(2) / 0.006).exp();
            }
            let alpha = alpha.min(1.);
            if alpha >= 0.012 {
                let upper = length * 0.62;
                let violet = hsla(0.74, 0.7, 0.7, 0.);
                let green = hsla(0.44, 0.8, 0.62, alpha * 0.7);
                let bright = hsla(0.39, 0.95, 0.78, alpha);
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(top)), size(px(4.5), px(upper))),
                    linear_gradient(180., linear_color_stop(violet, 0.), linear_color_stop(green, 1.)),
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(top + upper)), size(px(4.5), px(length - upper))),
                    linear_gradient(
                        180.,
                        linear_color_stop(bright, 0.),
                        linear_color_stop(hsla(0.39, 0.95, 0.78, 0.), 1.),
                    ),
                ));
            }
            x += 4.;
        }
    }
}

pub(super) fn front(sim: &mut Sim, grounds: &[Ground], bounds: Bounds, window: &mut Window) {
    icicles(sim, window);
    for ground in grounds {
        cap(sim, ground, window);
    }
    for glint in &sim.glints {
        let shine = (glint.life * PI).sin();
        let reach = 3.2 * shine;
        let color = hsla(0., 0., 1., shine);
        bar(window, glint.x - reach, glint.y - 0.4, reach * 2., 0.8, color);
        bar(window, glint.x - 0.4, glint.y - reach, 0.8, reach * 2., color);
    }
    for flake in &sim.flakes {
        match flake.kind {
            Kind::Dust => {
                glow(window, flake.x, flake.y, flake.r * 0.6, flake.r * 0.9, snow(flake.alpha * 0.7));
                disc(window, flake.x, flake.y, flake.r * 0.5, snow(flake.alpha));
            }
            Kind::Crystal => crystal(window, flake.x, flake.y, flake.r * 2., flake.angle, flake.alpha),
            Kind::Bokeh => {}
        }
    }
    bits(sim, window);
    if let Some(image) = sim.frost.image() {
        let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
    }
    for bead in &sim.beads {
        disc(window, bead.x, bead.y + bead.r * 0.3, bead.r, hsla(0.62, 0.6, 0.08, 0.35));
        disc(window, bead.x, bead.y, bead.r * 0.92, hsla(0.6, 0.7, 0.8, 0.25));
        disc(window, bead.x - bead.r * 0.35, bead.y - bead.r * 0.4, bead.r * 0.32, hsla(0., 0., 1., 0.85));
    }
    for flake in sim.flakes.iter().filter(|flake| flake.kind == Kind::Bokeh) {
        glow(window, flake.x, flake.y, flake.r * 0.5, flake.r * 0.7, snow(flake.alpha));
    }
    crack(sim, window);
    if let Some((x, y)) = sim.pointer {
        glow(window, x, y, 20., 90., hsla(0.07, 1., 0.62, 0.12));
    }
}

fn icicles(sim: &Sim, window: &mut Window) {
    let Some(bottom) = sim.tab_bottom else {
        return;
    };
    let width = sim.size.0;
    let mut ridge = PathBuilder::fill();
    ridge.move_to(point(px(0.), px(bottom)));
    let mut x = 0.;
    while x <= width {
        let y = bottom + 1.6 + (x * 0.07).sin() * 0.9 + (x * 0.23).sin() * 0.6;
        ridge.line_to(point(px(x), px(y)));
        x += 6.;
    }
    ridge.line_to(point(px(width), px(bottom)));
    ridge.close();
    if let Ok(path) = ridge.build() {
        window.paint_path(path, snow(0.55));
    }
    for icicle in &sim.icicles {
        let (x, length, w) = (icicle.x, icicle.length, icicle.width);
        if length < 1. {
            continue;
        }
        let tip = (x + icicle.bend, bottom + length);
        let mut body = PathBuilder::fill();
        body.move_to(point(px(x - w), px(bottom)));
        body.curve_to(point(px(tip.0), px(tip.1)), point(px(x - w * 0.3), px(bottom + length * 0.55)));
        body.curve_to(point(px(x + w), px(bottom)), point(px(x + w * 0.35), px(bottom + length * 0.55)));
        body.close();
        if let Ok(path) = body.build() {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(hsla(0.58, 0.8, 0.96, 0.92), 0.),
                    linear_color_stop(hsla(0.6, 0.75, 0.84, 0.5), 1.),
                ),
            );
        }
        let mut shine = PathBuilder::stroke(px(0.7));
        shine.move_to(point(px(x - w * 0.45), px(bottom + 2.)));
        shine.curve_to(
            point(px(tip.0 - 0.3), px(bottom + length * 0.8)),
            point(px(x - w * 0.2), px(bottom + length * 0.4)),
        );
        if let Ok(path) = shine.build() {
            window.paint_path(path, hsla(0., 0., 1., 0.75));
        }
        if length > 8. && icicle.drip > 0.18 {
            disc(window, tip.0, tip.1 + icicle.drip, icicle.drip * 1.7, hsla(0.58, 0.8, 0.92, 0.75));
        }
    }
}

/// The snow lying on one surface: a soft shadow line, the body shaded from
/// bright top to cool underside, and a bright crest.
fn cap(sim: &Sim, ground: &Ground, window: &mut Window) {
    let Some(pack) = sim.packs.get(&ground.surface) else {
        return;
    };
    if pack.heights.iter().all(|height| *height <= 0.25) {
        return;
    }
    let outline = |lift: f32| {
        let mut builder = PathBuilder::fill();
        builder.move_to(point(px(ground.left), px(ground.top + 1.5 + lift)));
        for (column, height) in pack.heights.iter().enumerate() {
            let x = ground.left + column as f32 * COLUMN + 1.;
            builder.line_to(point(px(x), px(ground.top + 1. + lift - height)));
        }
        builder.line_to(point(px(ground.left + ground.width), px(ground.top + 1.5 + lift)));
        builder.close();
        builder.build()
    };
    if let Ok(path) = outline(1.8) {
        window.paint_path(path, hsla(0.62, 0.5, 0.05, 0.35));
    }
    if let Ok(path) = outline(0.) {
        window.paint_path(
            path,
            linear_gradient(
                180.,
                linear_color_stop(hsla(0.6, 0.6, 1., 1.), 0.),
                linear_color_stop(hsla(0.59, 0.6, 0.84, 1.), 1.),
            ),
        );
    }
    let mut crest = PathBuilder::stroke(px(0.8));
    let mut drawing = false;
    for (column, height) in pack.heights.iter().enumerate() {
        let at = point(
            px(ground.left + column as f32 * COLUMN + 1.),
            px(ground.top + 1. - height),
        );
        if *height > 0.4 {
            if drawing {
                crest.line_to(at);
            } else {
                crest.move_to(at);
            }
            drawing = true;
        } else {
            drawing = false;
        }
    }
    if let Ok(path) = crest.build() {
        window.paint_path(path, hsla(0., 0., 1., 0.95));
    }
}

/// A six-armed dendrite.
fn crystal(window: &mut Window, x: f32, y: f32, radius: f32, angle: f32, alpha: f32) {
    glow(window, x, y, radius * 0.45, radius * 0.6, snow(alpha * 0.3));
    let mut arms = PathBuilder::stroke(px(1.));
    for arm in 0..6 {
        let a = angle + arm as f32 * TAU / 6.;
        let (dx, dy) = (a.cos(), a.sin());
        arms.move_to(point(px(x), px(y)));
        arms.line_to(point(px(x + dx * radius), px(y + dy * radius)));
        for (along, twig) in [(0.45, 0.35), (0.7, 0.25)] {
            let (bx, by) = (x + dx * radius * along, y + dy * radius * along);
            for side in [-1., 1.] {
                let b = a + side * PI / 3.;
                arms.move_to(point(px(bx), px(by)));
                arms.line_to(point(px(bx + b.cos() * radius * twig), px(by + b.sin() * radius * twig)));
            }
        }
    }
    if let Ok(path) = arms.build() {
        window.paint_path(path, snow(alpha));
    }
}

fn bits(sim: &Sim, window: &mut Window) {
    for bit in &sim.bits {
        match bit.kind {
            BitKind::Clump => {
                glow(window, bit.x, bit.y, bit.r * 0.7, bit.r * 0.6, snow(0.6));
                disc(window, bit.x, bit.y, bit.r * 0.75, snow(0.95));
            }
            BitKind::Drop => {
                let stretch = (bit.vy * 0.5).min(3.);
                window.paint_quad(
                    fill(
                        Bounds::new(point(px(bit.x - 1.2), px(bit.y - 1.2)), size(px(2.4), px(2.4 + stretch))),
                        hsla(0.58, 0.8, 0.9, 0.8),
                    )
                    .corner_radii(px(1.2)),
                );
            }
            BitKind::Splash => bar(window, bit.x, bit.y, 1.3, 1.3, hsla(0.58, 0.8, 0.9, bit.life * 0.8)),
            BitKind::Spark => {
                let reach = 2.6 * bit.life + 0.6;
                let color = hsla(0.55, 0.9, 0.9, bit.life);
                bar(window, bit.x - reach, bit.y - 0.45, reach * 2., 0.9, color);
                bar(window, bit.x - 0.45, bit.y - reach, 0.9, reach * 2., color);
            }
        }
    }
}

fn crack(sim: &Sim, window: &mut Window) {
    let Some(crack) = &sim.crack else {
        return;
    };
    let strength = if crack.age < 2.6 { 1. } else { (1. - (crack.age - 2.6) / 2.2).max(0.) };
    if crack.age < 0.35 {
        let (x, y) = crack.center;
        glow(window, x, y, 30., 120., hsla(0.58, 0.8, 0.95, 0.5 * (1. - crack.age / 0.35)));
    }
    for (offset, width, color) in [
        ((1., 1.2), 1.6, hsla(0.62, 0.6, 0.05, 0.55 * strength)),
        ((0., 0.), 0.9, hsla(0.58, 0.8, 0.97, 0.95 * strength)),
    ] {
        let mut lines = PathBuilder::stroke(px(width));
        for line in &crack.lines {
            for (index, (x, y)) in line.iter().enumerate() {
                let at = point(px(x + offset.0), px(y + offset.1));
                if index == 0 {
                    lines.move_to(at);
                } else {
                    lines.line_to(at);
                }
            }
        }
        if let Ok(path) = lines.build() {
            window.paint_path(path, color);
        }
    }
}
