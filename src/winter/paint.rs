//! Draws the winter scene with GPUI's primitives: quads for discs and aurora
//! columns, blurred drop shadows for soft flakes and glows, paths for snow
//! caps, icicles and cracks, and sprites for crystals and the frost.

use std::{
    f32::consts::{PI, TAU},
    sync::Arc,
};

use gpui::{
    BoxShadow, Corners, Hsla, Path, PathBuilder, Pixels, RenderImage, Window, fill, hsla,
    linear_color_stop, linear_gradient, point, px, size,
};
use image::{Frame, RgbaImage};

use super::{BitKind, COLUMN, Ground, Kind, Pack, Sim};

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
                    Bounds::new(point(px(x), px(top)), size(px(8.), px(upper))),
                    linear_gradient(180., linear_color_stop(violet, 0.), linear_color_stop(green, 1.)),
                ));
                window.paint_quad(fill(
                    Bounds::new(point(px(x), px(top + upper)), size(px(8.), px(length - upper))),
                    linear_gradient(
                        180.,
                        linear_color_stop(bright, 0.),
                        linear_color_stop(hsla(0.39, 0.95, 0.78, 0.), 1.),
                    ),
                ));
            }
            x += 8.;
        }
    }
}

pub(super) fn front(sim: &mut Sim, grounds: &[Ground], bounds: Bounds, window: &mut Window) {
    icicles(sim, window);
    for ground in grounds {
        if let Some(pack) = sim.packs.get_mut(&ground.surface)
            && let Some(mesh) = CapMesh::for_pack(pack, ground)
        {
            mesh.paint(window);
        }
    }
    for glint in &sim.glints {
        let shine = (glint.life * PI).sin();
        // A soft twinkle: a halo with a faint short cross through it.
        let reach = 2.4 * shine;
        glow(window, glint.x, glint.y, 0.9 * shine, 2.2, hsla(0.6, 0.8, 0.97, 0.7 * shine));
        let color = hsla(0., 0., 1., 0.55 * shine);
        bar(window, glint.x - reach, glint.y - 0.3, reach * 2., 0.6, color);
        bar(window, glint.x - 0.3, glint.y - reach, 0.6, reach * 2., color);
    }
    for flake in &sim.flakes {
        match flake.kind {
            Kind::Dust => {
                glow(window, flake.x, flake.y, flake.r * 0.6, flake.r * 0.9, snow(flake.alpha * 0.7));
                disc(window, flake.x, flake.y, flake.r * 0.5, snow(flake.alpha));
            }
            Kind::Crystal => crystal(sim, window, flake.x, flake.y, flake.r * 2., flake.angle, flake.alpha),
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

fn icicles(sim: &mut Sim, window: &mut Window) {
    let Some(bottom) = sim.tab_bottom else {
        return;
    };
    let width = sim.size.0;
    if !sim.ridge.as_ref().is_some_and(|ridge| ridge.width == width && ridge.bottom == bottom) {
        sim.ridge = Some(RidgeMesh::new(width, bottom));
    }
    if let Some(path) = sim.ridge.as_ref().and_then(|ridge| ridge.path.as_ref()) {
        window.paint_path(path.clone(), snow(0.55));
    }
    for icicle in &mut sim.icicles {
        if icicle.length < 1. {
            continue;
        }
        // Warm ice turns glassy: clearer and wetter.
        let wet = icicle.heat.min(1.);
        let shape = IceShape {
            x: icicle.x, top: bottom, length: icicle.length, width: icicle.width, bend: icicle.bend,
        };
        IceMesh::for_shape(&mut icicle.mesh, shape).paint(window, wet);
        let tip = shape.tip();
        if (icicle.length > 8. || wet > 0.) && icicle.drip > 0.18 {
            disc(window, tip.0, tip.1 + icicle.drip, icicle.drip * 1.7, hsla(0.58, 0.8, 0.92, 0.75));
        }
    }
    for shard in &sim.shards {
        IcePaths::new(IceShape {
            x: shard.x, top: shard.top, length: shard.length, width: shard.width, bend: shard.bend,
        }).paint(window, 0.5);
    }
}

pub(super) struct RidgeMesh {
    width: f32,
    bottom: f32,
    path: Option<Path<Pixels>>,
}

impl RidgeMesh {
    fn new(width: f32, bottom: f32) -> Self {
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
        Self { width, bottom, path: ridge.build().ok() }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct IceShape {
    x: f32,
    top: f32,
    length: f32,
    width: f32,
    bend: f32,
}

impl IceShape {
    fn tip(self) -> (f32, f32) {
        (self.x + self.bend, self.top + self.length)
    }
}

pub(super) struct IceMesh {
    shape: IceShape,
    paths: Option<IcePaths>,
}

impl IceMesh {
    fn for_shape(cache: &mut Option<Self>, shape: IceShape) -> IcePaths {
        if let Some(previous) = cache
            && previous.shape == shape
        {
            return previous.paths.get_or_insert_with(|| IcePaths::new(shape)).clone();
        }
        // Growing and falling ice usually has new geometry every frame.
        *cache = Some(Self { shape, paths: None });
        IcePaths::new(shape)
    }
}

/// The wetness tint can change without rebuilding the spike and its highlight.
#[derive(Clone)]
struct IcePaths {
    body: Option<Path<Pixels>>,
    shine: Option<Path<Pixels>>,
}

impl IcePaths {
    fn new(shape: IceShape) -> Self {
        let IceShape { x, top, length, width: w, .. } = shape;
        let tip = shape.tip();
        let mut body = PathBuilder::fill();
        body.move_to(point(px(x - w), px(top)));
        body.curve_to(point(px(tip.0), px(tip.1)), point(px(x - w * 0.3), px(top + length * 0.55)));
        body.curve_to(point(px(x + w), px(top)), point(px(x + w * 0.35), px(top + length * 0.55)));
        body.close();

        let mut shine = PathBuilder::stroke(px(0.7));
        shine.move_to(point(px(x - w * 0.45), px(top + 2.)));
        shine.curve_to(
            point(px(tip.0 - 0.3), px(top + length * 0.8)),
            point(px(x - w * 0.2), px(top + length * 0.4)),
        );
        Self { body: body.build().ok(), shine: shine.build().ok() }
    }

    fn paint(self, window: &mut Window, wet: f32) {
        if let Some(path) = self.body {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(hsla(0.58, 0.8, 0.96, 0.92 - wet * 0.3), 0.),
                    linear_color_stop(hsla(0.6, 0.75, 0.84, 0.5 - wet * 0.2), 1.),
                ),
            );
        }
        if let Some(path) = self.shine {
            window.paint_path(path, hsla(0., 0., 1., 0.75 + wet * 0.2));
        }
    }
}

pub(super) struct CapMesh {
    placement: (f32, f32, f32),
    heights: Vec<f32>,
    paths: Option<Box<CapPaths>>,
}

impl CapMesh {
    fn for_pack(pack: &mut Pack, ground: &Ground) -> Option<CapPaths> {
        if pack.heights.iter().all(|height| *height <= 0.25) {
            pack.mesh = None;
            return None;
        }
        let placement = (ground.left, ground.top, ground.width);
        let paths = match &mut pack.mesh {
            Some(cache) if cache.placement == placement && cache.heights == pack.heights => {
                let paths = cache.paths.get_or_insert_with(|| {
                    Box::new(CapPaths::new(ground, &pack.heights))
                });
                return Some(paths.as_ref().clone());
            }
            Some(cache) => {
                cache.placement = placement;
                cache.heights.clone_from(&pack.heights);
                &mut cache.paths
            }
            slot => &mut slot.insert(Self {
                placement,
                heights: pack.heights.clone(),
                paths: None,
            }).paths,
        };
        // Scrolling or changing accumulation owns the new paths for this frame.
        *paths = None;
        Some(CapPaths::new(ground, &pack.heights))
    }
}

#[derive(Clone)]
struct CapPaths {
    shadow: Option<Path<Pixels>>,
    body: Option<Path<Pixels>>,
    crest: Option<Path<Pixels>>,
}

impl CapPaths {
    /// A soft shadow line, the shaded snow body, and a bright crest.
    fn new(ground: &Ground, heights: &[f32]) -> Self {
        let outline = |lift: f32| {
            let mut builder = PathBuilder::fill();
            // The base sits on the zero-height line so bare stretches draw nothing.
            builder.move_to(point(px(ground.left), px(ground.top + 1. + lift)));
            for (column, height) in heights.iter().enumerate() {
                let x = ground.left + column as f32 * COLUMN + 1.;
                builder.line_to(point(px(x), px(ground.top + 1. + lift - height)));
            }
            builder.line_to(point(px(ground.left + ground.width), px(ground.top + 1. + lift)));
            builder.close();
            builder.build()
        };
        let mut crest = PathBuilder::stroke(px(0.8));
        let mut drawing = false;
        for (column, height) in heights.iter().enumerate() {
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
        Self {
            shadow: outline(1.).ok(),
            body: outline(0.).ok(),
            crest: crest.build().ok(),
        }
    }

    fn paint(self, window: &mut Window) {
        if let Some(path) = self.shadow {
            window.paint_path(path, hsla(0.62, 0.5, 0.2, 0.18));
        }
        if let Some(path) = self.body {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(hsla(0.6, 0.6, 1., 1.), 0.),
                    linear_color_stop(hsla(0.59, 0.6, 0.84, 1.), 1.),
                ),
            );
        }
        if let Some(path) = self.crest {
            window.paint_path(path, hsla(0., 0., 1., 0.95));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn snow_cap_tracks_layout_and_accumulation() {
        let mut ground = Ground { surface: super::super::Surface::Composer, left: 18.25, top: 43.75, width: 60. };
        let mut pack = Pack {
            heights: vec![4.; 30],
            mesh: None,
            depth: 11.,
            spill: [0.; 2],
            left: ground.left,
            top: Some(ground.top),
            seen: Instant::now(),
        };
        let bounds = |pack: &mut Pack, ground: &Ground| {
            CapMesh::for_pack(pack, ground).unwrap().body.as_ref().unwrap().bounds
        };
        let original = bounds(&mut pack, &ground);
        assert_eq!(bounds(&mut pack, &ground), original);
        assert_eq!(bounds(&mut pack, &ground), original);
        ground.top += 12.;
        let moved = bounds(&mut pack, &ground);
        assert_ne!(original, moved);
        pack.heights[15] += 3.;
        assert_ne!(bounds(&mut pack, &ground), moved);
        pack.heights.fill(0.);
        assert!(CapMesh::for_pack(&mut pack, &ground).is_none());
    }
}

// Crystal sprites: a dendrite and its halo, drawn once per turn step and
// opacity level, since GPUI tints no image and tessellating a path per crystal
// per frame is costly.
const SPRITE: usize = 64;
// How far the sprite reaches, in crystal radii (room for the halo).
const SPRITE_REACH: f32 = 1.5;
const TURNS: usize = 12;
const LEVELS: [f32; 4] = [0.78, 0.86, 0.94, 1.];

/// Every crystal sprite, indexed by turn step then opacity level.
pub(super) fn crystal_sprites() -> Vec<Arc<RenderImage>> {
    let mut sprites = Vec::with_capacity(TURNS * LEVELS.len());
    for turn in 0..TURNS {
        let coverage = dendrite(turn as f32 / TURNS as f32 * TAU / 6.);
        for level in LEVELS {
            // Snow white, hsla(0.6, 0.6, 0.97), in the texture's BGRA order.
            let mut pixels = Vec::with_capacity(SPRITE * SPRITE * 4);
            for (arm, halo) in &coverage {
                let alpha = 1. - (1. - halo * level * 0.3) * (1. - arm * level);
                pixels.extend_from_slice(&[252, 246, 243, (alpha * 255.) as u8]);
            }
            let image = RgbaImage::from_raw(SPRITE as u32, SPRITE as u32, pixels)
                .expect("the buffer matches the sprite size");
            sprites.push(Arc::new(RenderImage::new([Frame::new(image)])));
        }
    }
    sprites
}

/// Per pixel, how much of a six-armed dendrite turned by `angle` covers it,
/// and its halo.
fn dendrite(angle: f32) -> Vec<(f32, f32)> {
    let center = SPRITE as f32 / 2.;
    let radius = center / SPRITE_REACH;
    let mut segments = Vec::new();
    for arm in 0..6 {
        let a = angle + arm as f32 * TAU / 6.;
        let (dx, dy) = (a.cos(), a.sin());
        segments.push(((center, center), (center + dx * radius, center + dy * radius)));
        for (along, twig) in [(0.45, 0.35), (0.7, 0.25)] {
            let (bx, by) = (center + dx * radius * along, center + dy * radius * along);
            for side in [-1., 1.] {
                let b = a + side * PI / 3.;
                segments.push(((bx, by), (bx + b.cos() * radius * twig, by + b.sin() * radius * twig)));
            }
        }
    }
    let half_width = 1.1;
    let mut coverage = Vec::with_capacity(SPRITE * SPRITE);
    for row in 0..SPRITE {
        for column in 0..SPRITE {
            let p = (column as f32 + 0.5, row as f32 + 0.5);
            let distance = segments
                .iter()
                .map(|(a, b)| segment_distance(p, *a, *b))
                .fold(f32::MAX, f32::min);
            let arm = (half_width + 0.5 - distance).clamp(0., 1.);
            let from_center = (p.0 - center).hypot(p.1 - center) / (radius * 0.55);
            coverage.push((arm, (-from_center * from_center).exp()));
        }
    }
    coverage
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / (abx * abx + aby * aby)).clamp(0., 1.);
    (p.0 - a.0 - abx * t).hypot(p.1 - a.1 - aby * t)
}

/// A six-armed dendrite, from the sprite nearest its turn and opacity.
fn crystal(sim: &Sim, window: &mut Window, x: f32, y: f32, radius: f32, angle: f32, alpha: f32) {
    let turn = ((angle.rem_euclid(TAU / 6.) / (TAU / 6.)) * TURNS as f32).round() as usize % TURNS;
    let level = LEVELS
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - alpha).abs().total_cmp(&(b.1 - alpha).abs()))
        .map_or(0, |(index, _)| index);
    let Some(sprite) = sim.crystals.get(turn * LEVELS.len() + level) else {
        return;
    };
    let bounds = square(x, y, radius * SPRITE_REACH);
    let _ = window.paint_image(bounds, bounds, Corners::default(), sprite.clone(), 0, false);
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
