//! Weather for the seasonal themes. One simulation runs them all from a
//! [`Recipe`] each: 春樱 drops cherry petals that rest on the panels and
//! scatter from the pointer, 夏日 floats soap bubbles the pointer pops under
//! summer light, 金秋 tumbles maple and ginkgo leaves through golden beams,
//! 甜梦 drifts hearts, stars and sparkles up a pastel sky with a sparkle
//! trail behind the pointer. A running turn freshens the wind, a tool call
//! puffs a few motes out of the composer, a finished turn throws a shower,
//! a failed one brings a short rain. Motes far away are drawn behind the
//! interface, near ones in front of it.
//!
//! - `shapes`: the SVG outlines motes are drawn from.
//! - `paint`: drawing a frame.

mod paint;
mod shapes;

use std::time::Instant;

use gpui::{App, Hsla, Styled, Window};

use crate::{
    ambience::{Ground, Rng, Surface, View},
    theme::Effect,
};
use shapes::Shape;

const fn tint(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

const WHITE: Hsla = tint(0., 0., 1., 1.);

/// One coloured pass of a mote's drawing, `grow` times the mote's size.
#[derive(Clone, Copy)]
struct Layer {
    shape: Shape,
    color: Hsla,
    grow: f32,
}

const fn layer(shape: Shape, color: Hsla) -> Layer {
    Layer { shape, color, grow: 1. }
}

/// A white border behind a shape, as on a sticker.
const fn sticker(shape: Shape) -> Layer {
    Layer { shape, color: tint(0., 0., 1., 0.92), grow: 1.28 }
}

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    /// Falls, swaying, pushed by the wind.
    Fall,
    /// Rises slowly, wobbling.
    Rise,
}

/// A kind of mote: how it looks and moves.
struct Mote {
    layers: &'static [Layer],
    /// Smallest and largest size in pixels.
    size: (f32, f32),
    weight: f32,
    motion: Motion,
    /// Flips over as it goes (a leaf, a petal) rather than only turning.
    tumble: bool,
    /// Largest turn per frame, in radians.
    spin: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Pointer {
    /// Blows motes away and lifts resting ones.
    Blow,
    /// Pops the bubbles it touches.
    Pop,
    /// Leaves a trail of sparkles.
    Trail,
}

/// Small lights in the far layer.
struct Glow {
    count: f32,
    colors: &'static [Hsla],
    size: (f32, f32),
    /// Drawn as a four-pointed sparkle rather than a soft dot.
    sparkle: bool,
    /// Upward drift per frame.
    rise: f32,
}

/// Everything that makes one theme's weather.
pub(crate) struct Recipe {
    motes: &'static [Mote],
    /// Motes per million square pixels of window.
    density: f32,
    speed: f32,
    settle: bool,
    pointer: Pointer,
    glow: Glow,
    /// Sunbeams from the upper left, and their colour.
    beams: Option<Hsla>,
    /// A sun in the upper left corner.
    sun: bool,
    /// What a finished turn throws.
    shower: &'static [Mote],
    rain: Hsla,
    /// Decoration in a framed panel's upper right corner.
    corner: &'static [Layer],
    look: Look,
}

/// The theme's glass and backdrop.
struct Look {
    /// Backdrop veil, top and bottom.
    veil: (u32, u32),
    /// Glass, upper left and lower right.
    glass: (Hsla, Hsla),
    shade: Hsla,
    rim: Hsla,
    focus: Hsla,
}

const PETAL_PINK: &[Layer] = &[
    layer(Shape::Petal, tint(0.96, 0.82, 0.88, 0.95)),
    layer(Shape::PetalShade, tint(0.95, 0.75, 0.76, 0.55)),
    layer(Shape::PetalShine, tint(0., 0., 1., 0.6)),
];
const PETAL_PALE: &[Layer] = &[
    layer(Shape::Petal, tint(0.97, 0.7, 0.94, 0.95)),
    layer(Shape::PetalShade, tint(0.96, 0.75, 0.82, 0.5)),
    layer(Shape::PetalShine, tint(0., 0., 1., 0.7)),
];
// The corner mark: a deeper pink, to stand out on the pink glass.
const BLOSSOM_DEEP: &[Layer] = &[
    layer(Shape::Blossom, tint(0.95, 0.72, 0.8, 0.95)),
    layer(Shape::BlossomHeart, tint(0.93, 0.75, 0.55, 0.95)),
];
const BLOSSOM: &[Layer] = &[
    layer(Shape::Blossom, tint(0.96, 0.75, 0.9, 0.96)),
    layer(Shape::BlossomHeart, tint(0.94, 0.7, 0.62, 0.9)),
];

const SPRING_MOTES: &[Mote] = &[
    Mote { layers: PETAL_PINK, size: (12., 19.), weight: 6., motion: Motion::Fall, tumble: true, spin: 0.03 },
    Mote { layers: PETAL_PALE, size: (11., 17.), weight: 4., motion: Motion::Fall, tumble: true, spin: 0.03 },
    Mote { layers: BLOSSOM, size: (17., 24.), weight: 0.7, motion: Motion::Fall, tumble: false, spin: 0.012 },
];

const BUBBLE: &[Layer] = &[
    layer(Shape::BubbleFilm, tint(0.55, 0.9, 0.92, 0.12)),
    layer(Shape::BubbleIrisWarm, tint(0.9, 0.9, 0.78, 0.55)),
    layer(Shape::BubbleIrisCool, tint(0.47, 0.9, 0.62, 0.5)),
    layer(Shape::Bubble, tint(0.56, 0.5, 0.98, 0.85)),
    layer(Shape::BubbleShine, tint(0., 0., 1., 0.95)),
];

const SUMMER_MOTES: &[Mote] = &[Mote {
    layers: BUBBLE,
    size: (12., 34.),
    weight: 1.,
    motion: Motion::Rise,
    tumble: false,
    spin: 0.006,
}];

const MAPLE_RED: &[Layer] = &[
    layer(Shape::Maple, tint(0.005, 0.78, 0.5, 0.96)),
    layer(Shape::MapleVeins, tint(0.99, 0.8, 0.3, 0.5)),
];
const MAPLE_ORANGE: &[Layer] = &[
    layer(Shape::Maple, tint(0.065, 0.9, 0.55, 0.96)),
    layer(Shape::MapleVeins, tint(0.04, 0.85, 0.34, 0.45)),
];
const GINKGO: &[Layer] = &[
    layer(Shape::Ginkgo, tint(0.13, 0.95, 0.57, 0.96)),
    layer(Shape::GinkgoVeins, tint(0.11, 0.9, 0.38, 0.4)),
];

const AUTUMN_MOTES: &[Mote] = &[
    Mote { layers: MAPLE_RED, size: (15., 24.), weight: 4., motion: Motion::Fall, tumble: true, spin: 0.035 },
    Mote { layers: MAPLE_ORANGE, size: (14., 22.), weight: 3., motion: Motion::Fall, tumble: true, spin: 0.035 },
    Mote { layers: GINKGO, size: (13., 20.), weight: 3., motion: Motion::Fall, tumble: true, spin: 0.03 },
];

const HEART_PINK: &[Layer] = &[
    sticker(Shape::Heart),
    layer(Shape::Heart, tint(0.94, 0.88, 0.74, 0.95)),
    layer(Shape::HeartShine, tint(0., 0., 1., 0.75)),
];
const HEART_LILAC: &[Layer] = &[
    sticker(Shape::Heart),
    layer(Shape::Heart, tint(0.78, 0.72, 0.76, 0.95)),
    layer(Shape::HeartShine, tint(0., 0., 1., 0.75)),
];
const STAR_BUTTER: &[Layer] = &[
    sticker(Shape::Star),
    layer(Shape::Star, tint(0.12, 0.95, 0.68, 0.97)),
    layer(Shape::StarShine, tint(0., 0., 1., 0.8)),
];
const STAR_MINT: &[Layer] = &[
    sticker(Shape::Star),
    layer(Shape::Star, tint(0.45, 0.6, 0.66, 0.97)),
    layer(Shape::StarShine, tint(0., 0., 1., 0.8)),
];
const SPARKLE: &[Layer] = &[layer(Shape::Sparkle, tint(0., 0., 1., 0.95))];

const KAWAII_MOTES: &[Mote] = &[
    Mote { layers: HEART_PINK, size: (15., 25.), weight: 3., motion: Motion::Rise, tumble: false, spin: 0.01 },
    Mote { layers: HEART_LILAC, size: (13., 21.), weight: 2., motion: Motion::Rise, tumble: false, spin: 0.01 },
    Mote { layers: STAR_BUTTER, size: (14., 22.), weight: 2.5, motion: Motion::Rise, tumble: false, spin: 0.02 },
    Mote { layers: STAR_MINT, size: (12., 18.), weight: 1., motion: Motion::Rise, tumble: false, spin: 0.02 },
    Mote { layers: SPARKLE, size: (11., 17.), weight: 1.5, motion: Motion::Rise, tumble: false, spin: 0.004 },
];

const CONFETTI: &[Mote] = &[
    Mote { layers: &[layer(Shape::Confetti, tint(0.93, 0.85, 0.78, 0.95))], size: (8., 11.), weight: 1., motion: Motion::Fall, tumble: true, spin: 0.08 },
    Mote { layers: &[layer(Shape::Confetti, tint(0.78, 0.7, 0.8, 0.95))], size: (8., 11.), weight: 1., motion: Motion::Fall, tumble: true, spin: 0.08 },
    Mote { layers: &[layer(Shape::Confetti, tint(0.13, 0.95, 0.74, 0.95))], size: (8., 11.), weight: 1., motion: Motion::Fall, tumble: true, spin: 0.08 },
    Mote { layers: &[layer(Shape::Confetti, tint(0.45, 0.6, 0.72, 0.95))], size: (8., 11.), weight: 1., motion: Motion::Fall, tumble: true, spin: 0.08 },
    Mote { layers: HEART_PINK, size: (10., 15.), weight: 1., motion: Motion::Fall, tumble: true, spin: 0.04 },
];

const SPRING: Recipe = Recipe {
    motes: SPRING_MOTES,
    density: 48.,
    speed: 0.75,
    settle: true,
    pointer: Pointer::Blow,
    glow: Glow {
        count: 9.,
        colors: &[tint(0.13, 0.9, 0.86, 0.55), tint(0.95, 0.8, 0.9, 0.5)],
        size: (1.4, 3.),
        sparkle: false,
        rise: 0.12,
    },
    beams: Some(tint(0.11, 0.9, 0.94, 0.11)),
    sun: false,
    shower: SPRING_MOTES,
    rain: tint(0.58, 0.35, 0.72, 0.5),
    corner: BLOSSOM_DEEP,
    look: Look {
        veil: (0xfff5f8, 0xfbe1ea),
        glass: (tint(0., 0., 1., 0.7), tint(0.95, 0.85, 0.96, 0.56)),
        shade: tint(0.95, 0.45, 0.45, 0.16),
        rim: tint(0., 0., 1., 0.8),
        focus: tint(0.95, 0.65, 0.68, 0.9),
    },
};

const SUMMER: Recipe = Recipe {
    motes: SUMMER_MOTES,
    density: 9.,
    speed: 0.55,
    settle: false,
    pointer: Pointer::Pop,
    glow: Glow {
        count: 16.,
        colors: &[tint(0.15, 1., 0.92, 0.9), tint(0., 0., 1., 0.95), tint(0.52, 0.9, 0.9, 0.8)],
        size: (3., 6.),
        sparkle: true,
        rise: 0.,
    },
    beams: Some(tint(0.14, 1., 0.95, 0.13)),
    sun: true,
    shower: SUMMER_MOTES,
    rain: tint(0.57, 0.55, 0.62, 0.55),
    corner: &[layer(Shape::Sparkle, tint(0.13, 1., 0.62, 0.85))],
    look: Look {
        veil: (0xf3fbff, 0xdbeffd),
        glass: (tint(0., 0., 1., 0.72), tint(0.55, 0.85, 0.95, 0.56)),
        shade: tint(0.58, 0.6, 0.35, 0.16),
        rim: tint(0., 0., 1., 0.85),
        focus: tint(0.56, 0.75, 0.52, 0.9),
    },
};

const AUTUMN: Recipe = Recipe {
    motes: AUTUMN_MOTES,
    density: 24.,
    speed: 0.9,
    settle: true,
    pointer: Pointer::Blow,
    glow: Glow {
        count: 14.,
        colors: &[tint(0.11, 0.95, 0.78, 0.6), tint(0.08, 0.9, 0.85, 0.45)],
        size: (1.3, 2.8),
        sparkle: false,
        rise: 0.05,
    },
    beams: Some(tint(0.1, 1., 0.78, 0.13)),
    sun: false,
    shower: AUTUMN_MOTES,
    rain: tint(0.07, 0.25, 0.45, 0.45),
    corner: MAPLE_ORANGE,
    look: Look {
        veil: (0xfff5e8, 0xf5dcc0),
        glass: (tint(0.11, 0.9, 0.98, 0.72), tint(0.08, 0.75, 0.9, 0.58)),
        shade: tint(0.05, 0.6, 0.3, 0.18),
        rim: tint(0.1, 0.9, 0.97, 0.85),
        focus: tint(0.06, 0.75, 0.52, 0.9),
    },
};

const KAWAII: Recipe = Recipe {
    motes: KAWAII_MOTES,
    density: 15.,
    speed: 0.45,
    settle: false,
    pointer: Pointer::Trail,
    glow: Glow {
        count: 14.,
        colors: &[tint(0.93, 0.9, 0.86, 0.9), tint(0.13, 0.95, 0.82, 0.9), tint(0.78, 0.8, 0.88, 0.9), tint(0., 0., 1., 0.95)],
        size: (3., 6.),
        sparkle: true,
        rise: 0.,
    },
    beams: None,
    sun: false,
    shower: CONFETTI,
    rain: tint(0.6, 0.7, 0.78, 0.6),
    corner: HEART_PINK,
    look: Look {
        veil: (0xfdf6ff, 0xf6e1fb),
        glass: (tint(0., 0., 1., 0.72), tint(0.85, 0.8, 0.96, 0.58)),
        shade: tint(0.8, 0.5, 0.45, 0.16),
        rim: tint(0., 0., 1., 0.85),
        focus: tint(0.92, 0.8, 0.7, 0.95),
    },
};

fn recipe(effect: Effect) -> &'static Recipe {
    match effect {
        // The other effects have weather of their own and never ask.
        Effect::Spring | Effect::Winter | Effect::Xiaoke | Effect::Abyss => &SPRING,
        Effect::Summer => &SUMMER,
        Effect::Autumn => &AUTUMN,
        Effect::Kawaii => &KAWAII,
    }
}

/// The backdrop veil's top and bottom colours.
pub(crate) fn veil(effect: Effect) -> (u32, u32) {
    recipe(effect).look.veil
}

/// A pane of tinted glass: bright at the top left, the season's colour
/// lower down, a white rim of light along the top and a soft shadow.
pub(crate) fn glass<E: Styled>(effect: Effect, element: E, corners: [f32; 4], strong: bool) -> E {
    let look = &recipe(effect).look;
    let fade = if strong { 1. } else { 0.74 };
    let shadow = |color: Hsla, y: f32, blur: f32, inset: bool| gpui::BoxShadow {
        color,
        offset: gpui::point(gpui::px(0.), gpui::px(y)),
        blur_radius: gpui::px(blur),
        spread_radius: gpui::px(0.),
        inset,
    };
    let (top, bottom) = look.glass;
    element
        .rounded_tl(gpui::px(corners[0]))
        .rounded_tr(gpui::px(corners[1]))
        .rounded_br(gpui::px(corners[2]))
        .rounded_bl(gpui::px(corners[3]))
        .bg(gpui::linear_gradient(
            160.,
            gpui::linear_color_stop(top.opacity(fade), 0.),
            gpui::linear_color_stop(bottom.opacity(fade), 1.),
        ))
        .shadow(vec![
            shadow(look.shade, 14., 30., false),
            shadow(look.shade.opacity(0.6), 2., 6., false),
            shadow(tint(0., 0., 1., 0.95), 1.5, 0., true),
            shadow(look.shade.opacity(0.7), -10., 20., true),
        ])
}

pub(crate) fn edge(effect: Effect, focused: bool) -> Hsla {
    let look = &recipe(effect).look;
    if focused { look.focus } else { look.rim }
}

#[derive(Clone, Copy, PartialEq)]
enum Rest {
    Air,
    /// Lying on a surface, `x` from its left edge, for `left` more seconds.
    On { surface: Surface, x: f32, left: f32 },
}

struct Body {
    mote: &'static Mote,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    /// Nearness, 0.35 (far, behind the interface) to 1.
    z: f32,
    size: f32,
    angle: f32,
    spin: f32,
    flip: f32,
    flip_rate: f32,
    phase: f32,
    sway_rate: f32,
    /// Fades in when it appears and out when it goes.
    fade: f32,
    /// Seconds left for a bubble before it pops, for a shower's mote before
    /// it fades.
    life: f32,
    /// Thrown by an event rather than part of the steady weather: not
    /// replaced when it goes.
    extra: bool,
    rest: Rest,
}

/// Far motes, behind the interface.
const FAR: f32 = 0.62;

struct Light {
    x: f32,
    y: f32,
    size: f32,
    color: Hsla,
    phase: f32,
    rate: f32,
}

/// A bubble's burst, or a sparkle the pointer left.
struct Pop {
    x: f32,
    y: f32,
    size: f32,
    age: f32,
    vx: f32,
    vy: f32,
    sparkle: Option<Hsla>,
}

struct Drop {
    x: f32,
    y: f32,
    speed: f32,
    length: f32,
}

pub(crate) struct Sim {
    recipe: &'static Recipe,
    rng: Rng,
    last: Instant,
    dt: f32,
    t: f32,
    size: (f32, f32),
    bodies: Vec<Body>,
    lights: Vec<Light>,
    pops: Vec<Pop>,
    drops: Vec<Drop>,
    /// Seconds of rain left.
    rain: f32,
    think: f32,
    think_target: f32,
    /// A burst of wind that dies away.
    gust: f32,
    /// Brightness of a finished turn's flash.
    flash: f32,
    pointer: Option<(f32, f32)>,
    last_pointer: Option<(f32, f32)>,
    grounds: Vec<Ground>,
    composer: Option<Ground>,
}

impl Sim {
    pub(crate) fn new(effect: Effect, size: (f32, f32)) -> Self {
        let mut sim = Self {
            recipe: recipe(effect),
            rng: Rng::seeded(),
            last: Instant::now(),
            dt: 0.,
            t: 0.,
            size,
            bodies: Vec::new(),
            lights: Vec::new(),
            pops: Vec::new(),
            drops: Vec::new(),
            rain: 0.,
            think: 0.,
            think_target: 0.,
            gust: 0.,
            flash: 0.,
            pointer: None,
            last_pointer: None,
            grounds: Vec::new(),
            composer: None,
        };
        sim.populate();
        sim
    }

    fn area(&self) -> f32 {
        (self.size.0 * self.size.1 / 1_000_000.).max(0.3)
    }

    fn populate(&mut self) {
        let steady = (self.recipe.density * self.area()).round().max(4.) as usize;
        let count = self.bodies.iter().filter(|body| !body.extra).count();
        for _ in count..steady {
            let body = self.body(false);
            self.bodies.push(body);
        }
        let lights = (self.recipe.glow.count * self.area()).round() as usize;
        self.lights.truncate(lights);
        while self.lights.len() < lights {
            let light = self.light();
            self.lights.push(light);
        }
    }

    fn pick(&mut self, motes: &'static [Mote]) -> &'static Mote {
        let total: f32 = motes.iter().map(|mote| mote.weight).sum();
        let mut roll = self.rng.next() * total;
        for mote in motes {
            if roll < mote.weight {
                return mote;
            }
            roll -= mote.weight;
        }
        &motes[0]
    }

    /// A mote of the steady weather; `entering` ones start just off screen,
    /// the first ones anywhere.
    fn body(&mut self, entering: bool) -> Body {
        let mote = self.pick(self.recipe.motes);
        let (width, height) = self.size;
        let rng = &mut self.rng;
        let y = if !entering {
            rng.next() * height
        } else if mote.motion == Motion::Fall {
            -30. - rng.next() * 60.
        } else {
            height + 30. + rng.next() * 60.
        };
        let x = rng.next() * (width + 120.) - 60.;
        let mut body = self.spawn(mote, x, y, false);
        body.fade = if entering { 1. } else { 0. };
        body
    }

    fn spawn(&mut self, mote: &'static Mote, x: f32, y: f32, extra: bool) -> Body {
        let rng = &mut self.rng;
        let z = 0.35 + rng.next() * 0.65;
        let size = mote.size.0 + (mote.size.1 - mote.size.0) * rng.next();
        Body {
            mote,
            x,
            y,
            vx: 0.,
            vy: 0.,
            z,
            size: size * (0.65 + z * 0.35),
            angle: rng.next() * std::f32::consts::TAU,
            spin: rng.spread(2.) * mote.spin,
            flip: rng.next() * std::f32::consts::TAU,
            flip_rate: 0.02 + rng.next() * 0.05,
            phase: rng.next() * std::f32::consts::TAU,
            sway_rate: 0.4 + rng.next() * 1.1,
            fade: 0.,
            life: 4. + rng.next() * 12.,
            extra,
            rest: Rest::Air,
        }
    }

    fn light(&mut self) -> Light {
        let glow = &self.recipe.glow;
        let rng = &mut self.rng;
        Light {
            x: rng.next() * self.size.0,
            y: rng.next() * self.size.1,
            size: glow.size.0 + (glow.size.1 - glow.size.0) * rng.next(),
            color: glow.colors[(rng.next() * glow.colors.len() as f32) as usize % glow.colors.len()],
            phase: rng.next() * std::f32::consts::TAU,
            rate: 0.6 + rng.next() * 1.4,
        }
    }

    fn wind(&self) -> f32 {
        let t = self.t;
        let breeze = (t * 0.21).sin() + 0.55 * (t * 0.53 + 1.1).sin() + 0.25 * (t * 1.37 + 0.4).sin();
        0.25 + breeze * 0.35 + self.think * 1.2 + self.gust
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
        self.gust *= (1. - 0.012 * k).max(0.);
        self.flash = (self.flash - 0.01 * k).max(0.);
        let rise = self.recipe.glow.rise * (1. + self.think);
        let height = self.size.1;
        for light in &mut self.lights {
            light.y -= rise * k;
            light.x += (self.t * 0.3 + light.phase).sin() * 0.08 * k;
            if light.y < -10. {
                light.y = height + 10.;
            }
        }
    }

    pub(crate) fn paint_back(&self, _: gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut App) {
        paint::back(self, window, cx);
    }

    pub(crate) fn frame(&mut self, view: &View, covered: bool, window: &mut Window, cx: &mut App) {
        self.grounds.clone_from(&view.grounds);
        self.composer = view.grounds.iter().copied().find(|ground| ground.surface == Surface::Composer);
        self.step();
        if !covered {
            paint::front(self, view, window, cx);
        }
    }

    pub(crate) fn set_thinking(&mut self, on: bool) {
        self.think_target = if on { 1. } else { 0. };
    }

    /// A puff of motes out of the composer.
    pub(crate) fn tool_call(&mut self) {
        let (x, y, width) = self.source();
        for _ in 0..5 {
            let mote = self.pick(self.recipe.motes);
            let at = x + self.rng.spread(width * 0.6);
            let mut body = self.spawn(mote, at, y, true);
            body.z = 0.75 + self.rng.next() * 0.25;
            body.vx = self.rng.spread(3.);
            body.vy = -2.2 - self.rng.next() * 2.;
            body.fade = 1.;
            body.life = 2.5 + self.rng.next() * 2.;
            self.bodies.push(body);
        }
        self.gust += 0.4;
    }

    /// A shower over the whole window and a flash of light.
    pub(crate) fn complete(&mut self) {
        let (width, height) = self.size;
        for _ in 0..36 {
            let mote = self.pick(self.recipe.shower);
            let x = self.rng.next() * width;
            let y = if mote.motion == Motion::Fall {
                -20. - self.rng.next() * height * 0.5
            } else {
                height + 20. + self.rng.next() * height * 0.4
            };
            let mut body = self.spawn(mote, x, y, true);
            body.z = FAR + self.rng.next() * (1. - FAR);
            body.fade = 1.;
            body.life = 8. + self.rng.next() * 4.;
            self.bodies.push(body);
        }
        self.flash = 1.;
        self.gust += 1.2;
    }

    pub(crate) fn error(&mut self) {
        self.rain = 3.5;
    }

    /// Where a puff comes from: the composer's top, or the window's bottom.
    fn source(&self) -> (f32, f32, f32) {
        match self.composer {
            Some(ground) => (ground.left + ground.width / 2., ground.top - 4., ground.width),
            None => (self.size.0 / 2., self.size.1 - 80., self.size.0 / 2.),
        }
    }

    fn step(&mut self) {
        let k = self.dt * 60.;
        self.step_pointer(k);
        self.step_bodies(k);
        self.step_pops(k);
        self.step_rain(k);
        let steady = (self.recipe.density * self.area()).round().max(4.) as usize;
        let count = self.bodies.iter().filter(|body| !body.extra).count();
        for _ in count..steady {
            let body = self.body(true);
            self.bodies.push(body);
        }
    }

    fn step_pointer(&mut self, k: f32) {
        let Some((px, py)) = self.pointer else {
            return;
        };
        let moved = self.last_pointer.map_or(0., |(x, y)| (px - x).hypot(py - y));
        match self.recipe.pointer {
            Pointer::Blow => {
                let reach = 90.;
                let push = 0.35 + (moved * 0.06).min(2.5);
                for body in &mut self.bodies {
                    let (dx, dy) = (body.x - px, body.y - py);
                    let distance = dx.hypot(dy);
                    if distance > reach || distance < 0.1 || body.z < FAR {
                        continue;
                    }
                    let strength = (1. - distance / reach) * push;
                    if let Rest::On { .. } = body.rest {
                        if moved < 1.5 {
                            continue;
                        }
                        body.rest = Rest::Air;
                        body.vy = -1.5;
                    }
                    body.vx += dx / distance * strength * k;
                    body.vy += dy / distance * strength * k * 0.7;
                }
            }
            Pointer::Pop => {
                let mut burst = Vec::new();
                self.bodies.retain(|body| {
                    let hit = body.z >= FAR && (body.x - px).hypot(body.y - py) < body.size * 0.5 + 4.;
                    if hit {
                        burst.push((body.x, body.y, body.size));
                    }
                    !hit
                });
                for (x, y, size) in burst {
                    self.pop(x, y, size);
                }
            }
            Pointer::Trail => {
                if moved > 2. {
                    let colors = self.recipe.glow.colors;
                    let count = ((moved / 9.) as usize).clamp(1, 4);
                    for _ in 0..count {
                        let color = colors[(self.rng.next() * colors.len() as f32) as usize % colors.len()];
                        self.pops.push(Pop {
                            x: px + self.rng.spread(10.),
                            y: py + self.rng.spread(10.),
                            size: 5. + self.rng.next() * 6.,
                            age: 0.,
                            vx: self.rng.spread(0.8),
                            vy: 0.3 + self.rng.next() * 0.6,
                            sparkle: Some(color),
                        });
                    }
                }
            }
        }
    }

    fn pop(&mut self, x: f32, y: f32, size: f32) {
        self.pops.push(Pop { x, y, size, age: 0., vx: 0., vy: 0., sparkle: None });
        for _ in 0..5 {
            let a = self.rng.next() * std::f32::consts::TAU;
            self.pops.push(Pop {
                x,
                y,
                size: 3. + self.rng.next() * 3.,
                age: 0.,
                vx: a.cos() * (1. + self.rng.next() * 1.5),
                vy: a.sin() * (1. + self.rng.next() * 1.5),
                sparkle: Some(WHITE.opacity(0.9)),
            });
        }
    }

    fn step_bodies(&mut self, k: f32) {
        let wind = self.wind();
        let (width, height) = self.size;
        let speed = self.recipe.speed * (1. + self.think * 0.35);
        let t = self.t;
        let dt = self.dt;
        let mut popped = Vec::new();
        let mut resting: Vec<(Surface, usize)> = Vec::new();
        for body in &mut self.bodies {
            if let Rest::On { surface, .. } = body.rest {
                match resting.iter_mut().find(|(seen, _)| *seen == surface) {
                    Some((_, count)) => *count += 1,
                    None => resting.push((surface, 1)),
                }
            }
        }
        for index in 0..self.bodies.len() {
            let body = &mut self.bodies[index];
            body.fade = (body.fade + 0.03 * k).min(1.);
            body.angle += body.spin * k;
            if body.mote.tumble {
                body.flip += body.flip_rate * k;
            }
            if let Rest::On { surface, x, left } = body.rest {
                let ground = self.grounds.iter().find(|ground| ground.surface == surface);
                match ground {
                    Some(ground) if left > 0. => {
                        body.x = ground.left + x;
                        body.y = ground.top - body.size * 0.18;
                        body.rest = Rest::On { surface, x, left: left - dt };
                        body.spin = 0.;
                        body.flip = 0.;
                    }
                    // Time's up or the surface went: slide off and fall on.
                    _ => {
                        body.rest = Rest::Air;
                        body.vy = 0.4;
                        body.vx = wind;
                        body.spin = (self.rng.next() - 0.5) * 2. * body.mote.spin;
                    }
                }
                continue;
            }
            let sway = (t * body.sway_rate + body.phase).sin();
            let (target_vx, target_vy) = match body.mote.motion {
                Motion::Fall => (
                    wind * (0.4 + body.z) + sway * 0.7,
                    speed * (0.55 + body.z * 0.75) * (0.75 + 0.25 * body.flip.cos().abs()),
                ),
                Motion::Rise => (
                    wind * 0.35 * body.z + sway * 0.45,
                    -speed * (0.45 + body.z * 0.6),
                ),
            };
            body.vx += (target_vx - body.vx) * (0.04 * k).min(1.);
            body.vy += (target_vy - body.vy) * (0.04 * k).min(1.);
            let previous = body.y;
            body.x += body.vx * k;
            body.y += body.vy * k;
            if self.recipe.settle && body.z >= FAR && body.vy > 0. && !body.extra {
                for ground in &self.grounds {
                    let crossed = previous <= ground.top && body.y > ground.top;
                    let within = body.x > ground.left && body.x < ground.left + ground.width;
                    let room = resting
                        .iter()
                        .find(|(surface, _)| *surface == ground.surface)
                        .map_or(0, |(_, count)| *count)
                        < (ground.width / 28.) as usize;
                    if crossed && within && room && self.rng.next() < 0.7 {
                        body.rest = Rest::On {
                            surface: ground.surface,
                            x: body.x - ground.left,
                            left: 4. + self.rng.next() * 9.,
                        };
                        match resting.iter_mut().find(|(seen, _)| *seen == ground.surface) {
                            Some((_, count)) => *count += 1,
                            None => resting.push((ground.surface, 1)),
                        }
                        break;
                    }
                }
            }
            if body.extra || self.recipe.pointer == Pointer::Pop {
                body.life -= dt;
            }
            let gone = body.y > height + 60. || body.y < -90. || body.x < -80. || body.x > width + 80.;
            if self.recipe.pointer == Pointer::Pop && body.life <= 0. && !gone {
                popped.push((index, body.x, body.y, body.size));
                continue;
            }
            if gone || (body.extra && body.life <= 0.) {
                popped.push((index, f32::NAN, 0., 0.));
            }
        }
        for (index, x, y, size) in popped.into_iter().rev() {
            let body = self.bodies.swap_remove(index);
            if !x.is_nan() && body.z >= FAR {
                self.pop(x, y, size);
            }
        }
    }

    fn step_pops(&mut self, k: f32) {
        for pop in &mut self.pops {
            pop.age += 0.03 * k;
            pop.x += pop.vx * k;
            pop.y += pop.vy * k;
            pop.vy += 0.03 * k;
        }
        self.pops.retain(|pop| pop.age < 1.);
    }

    fn step_rain(&mut self, k: f32) {
        self.rain = (self.rain - self.dt).max(0.);
        let (width, height) = self.size;
        if self.rain > 0. {
            let wanted = (180. * self.area() * (self.rain / 3.5).min(1.).sqrt()) as usize;
            for _ in self.drops.len()..wanted {
                let drop = Drop {
                    x: self.rng.next() * width,
                    y: -self.rng.next() * height * 0.3,
                    speed: 12. + self.rng.next() * 8.,
                    length: 10. + self.rng.next() * 14.,
                };
                self.drops.push(drop);
            }
        }
        for drop in &mut self.drops {
            drop.y += drop.speed * k;
        }
        let raining = self.rain > 0.;
        let rng = &mut self.rng;
        for drop in &mut self.drops {
            if drop.y > height && raining {
                drop.y = -rng.next() * 40.;
                drop.x = rng.next() * width;
            }
        }
        self.drops.retain(|drop| drop.y <= height + drop.length);
    }
}
