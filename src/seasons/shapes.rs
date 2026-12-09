//! The outlines the seasonal motes are drawn from: small SVGs on a 48px
//! square, centered, rasterized once as alpha masks by GPUI's sprite atlas
//! and then tinted, turned and squashed per mote at paint time.

use std::{f32::consts::TAU, sync::LazyLock};

use gpui::SharedString;

/// The side of the square every shape is drawn on.
pub(crate) const BOX: f32 = 48.;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shape {
    Petal,
    PetalShade,
    PetalShine,
    Blossom,
    BlossomHeart,
    Maple,
    MapleVeins,
    Ginkgo,
    GinkgoVeins,
    Bubble,
    BubbleFilm,
    BubbleIrisWarm,
    BubbleIrisCool,
    BubbleShine,
    Heart,
    HeartShine,
    Star,
    StarShine,
    Sparkle,
    Confetti,
    Ring,
    Circle,
    Drop,
    Snowflake,
    Leaf,
    LeafVein,
    Moon,
}

const COUNT: usize = 27;

const ALL: [Shape; COUNT] = [
    Shape::Petal,
    Shape::PetalShade,
    Shape::PetalShine,
    Shape::Blossom,
    Shape::BlossomHeart,
    Shape::Maple,
    Shape::MapleVeins,
    Shape::Ginkgo,
    Shape::GinkgoVeins,
    Shape::Bubble,
    Shape::BubbleFilm,
    Shape::BubbleIrisWarm,
    Shape::BubbleIrisCool,
    Shape::BubbleShine,
    Shape::Heart,
    Shape::HeartShine,
    Shape::Star,
    Shape::StarShine,
    Shape::Sparkle,
    Shape::Confetti,
    Shape::Ring,
    Shape::Circle,
    Shape::Drop,
    Shape::Snowflake,
    Shape::Leaf,
    Shape::LeafVein,
    Shape::Moon,
];

struct Drawn {
    key: SharedString,
    svg: Vec<u8>,
}

static DRAWN: LazyLock<Vec<Drawn>> = LazyLock::new(|| {
    ALL.iter()
        .map(|shape| Drawn {
            key: format!("lite-season:{shape:?}").into(),
            svg: format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="48" height="48">{}</svg>"#,
                body(*shape)
            )
            .into_bytes(),
        })
        .collect()
});

impl Shape {
    fn index(self) -> usize {
        ALL.iter().position(|shape| *shape == self).expect("every shape is listed")
    }

    /// The atlas key and the SVG source.
    pub(super) fn source(self) -> (SharedString, &'static [u8]) {
        let drawn = &DRAWN[self.index()];
        (drawn.key.clone(), drawn.svg.as_slice())
    }
}

// A sakura petal, notched at its tip, pointing up.
const PETAL: &str = "M24 44 C14 38 9 27 12 15 C14 9 19 7 22.5 11 L24 14 L25.5 11 C29 7 34 9 36 15 C39 27 34 38 24 44 Z";
// The same petal, half size, growing up out of the center: a blossom's petal.
const BLOSSOM_PETAL: &str = "M24 24 C18.5 20.5 16 14 17.5 8 C18.5 5 21 4 23 6 L24 7.5 L25 6 C27 4 29.5 5 30.5 8 C32 14 29.5 20.5 24 24 Z";
const HEART: &str = "M24 42 C12 34 5 26 6 17 C7 10 13 7 18 8 C21 9 23 11 24 14 C25 11 27 9 30 8 C35 7 41 10 42 17 C43 26 36 34 24 42 Z";

fn body(shape: Shape) -> String {
    match shape {
        Shape::Petal => format!(r#"<path d="{PETAL}"/>"#),
        Shape::PetalShade => r#"<path d="M24 44 C19 40 17 35 18 30 C21 33 27 33 30 30 C31 35 29 40 24 44 Z"/>"#.into(),
        Shape::PetalShine => r#"<path d="M16.5 17 C17.5 13 21 12.5 22 16 C21 22 19 26 17 28.5 C15 25 15 21 16.5 17 Z"/>"#.into(),
        Shape::Blossom => (0..5)
            .map(|petal| format!(r#"<path d="{BLOSSOM_PETAL}" transform="rotate({} 24 24)"/>"#, petal * 72))
            .collect(),
        Shape::BlossomHeart => {
            let mut heart = r#"<circle cx="24" cy="24" r="3.6"/>"#.to_owned();
            for stamen in 0..7 {
                let a = stamen as f32 / 7. * TAU;
                heart += &format!(
                    r#"<circle cx="{:.2}" cy="{:.2}" r="1.3"/>"#,
                    24. + a.cos() * 6.5,
                    24. + a.sin() * 6.5
                );
            }
            heart
        }
        Shape::Maple => format!(
            r#"<path d="{}"/><path d="M23.2 30 L23.4 46 L24.8 46 L24.8 30 Z"/>"#,
            maple(1.)
        ),
        Shape::MapleVeins => {
            let tips = [-90f32, -30., -150., 25., 155.];
            tips.iter()
                .map(|deg| {
                    let a = deg.to_radians();
                    format!(
                        r#"<path d="M24 28 L{:.2} {:.2}" stroke="black" stroke-width="1.1" stroke-linecap="round" fill="none"/>"#,
                        24. + a.cos() * 15.,
                        28. + a.sin() * 15.
                    )
                })
                .collect()
        }
        Shape::Ginkgo => concat!(
            r#"<path d="M24 31 C16 29 6.5 22 4 11.5 C10 6 18 5 22.5 8.5 L24 13.5 L25.5 8.5 C30 5 38 6 44 11.5 C41.5 22 32 29 24 31 Z"/>"#,
            r#"<path d="M23.3 30 L23 46 L25 46 L24.7 30 Z"/>"#
        )
        .into(),
        Shape::GinkgoVeins => (0..9)
            .map(|line| {
                let a = (-160. + line as f32 * 17.5f32).to_radians();
                format!(
                    r#"<path d="M24 30 L{:.2} {:.2}" stroke="black" stroke-width="0.7" fill="none"/>"#,
                    24. + a.cos() * 17.,
                    30. + a.sin() * 17.
                )
            })
            .collect(),
        Shape::Bubble => r#"<circle cx="24" cy="24" r="20" fill="none" stroke="black" stroke-width="1.5"/>"#.into(),
        Shape::BubbleFilm => r#"<circle cx="24" cy="24" r="20"/>"#.into(),
        Shape::BubbleIrisWarm => r#"<path d="M8.5 31 A17.5 17.5 0 0 0 29 40.6" fill="none" stroke="black" stroke-width="3" stroke-linecap="round"/>"#.into(),
        Shape::BubbleIrisCool => r#"<path d="M33 9.5 A17.5 17.5 0 0 1 41.2 26" fill="none" stroke="black" stroke-width="2.6" stroke-linecap="round"/>"#.into(),
        Shape::BubbleShine => concat!(
            r#"<ellipse cx="15.5" cy="15" rx="5.2" ry="3" transform="rotate(-40 15.5 15)"/>"#,
            r#"<circle cx="22" cy="10.5" r="1.4"/>"#
        )
        .into(),
        Shape::Heart => format!(r#"<path d="{HEART}"/>"#),
        Shape::HeartShine => r#"<path d="M12 15.5 C13 12 16 11 18.5 12 C16 14 14 17.5 13 21 C11.8 19.5 11.5 17.5 12 15.5 Z"/>"#.into(),
        Shape::Star => format!(
            r#"<polygon points="{}" stroke="black" stroke-width="3.5" stroke-linejoin="round"/>"#,
            star()
        ),
        Shape::StarShine => r#"<circle cx="19" cy="18" r="2.6"/>"#.into(),
        Shape::Sparkle => r#"<path d="M24 3 C25.2 18 30 22.8 45 24 C30 25.2 25.2 30 24 45 C22.8 30 18 25.2 3 24 C18 22.8 22.8 18 24 3 Z"/>"#.into(),
        Shape::Confetti => r#"<rect x="13" y="19" width="22" height="10" rx="3"/>"#.into(),
        Shape::Ring => r#"<circle cx="24" cy="24" r="20" fill="none" stroke="black" stroke-width="2.2"/>"#.into(),
        Shape::Circle => r#"<circle cx="24" cy="24" r="20"/>"#.into(),
        Shape::Drop => r#"<path d="M24 4 C30 15 38 23 38 31 C38 39 31.5 44 24 44 C16.5 44 10 39 10 31 C10 23 18 15 24 4 Z"/>"#.into(),
        Shape::Snowflake => (0..6)
            .map(|arm| {
                format!(
                    concat!(
                        r#"<g transform="rotate({} 24 24)" stroke="black" stroke-width="2.4" stroke-linecap="round" fill="none">"#,
                        r#"<path d="M24 24 L24 4"/><path d="M24 11 L19 6.5 M24 11 L29 6.5"/><path d="M24 17.5 L20.5 14 M24 17.5 L27.5 14"/></g>"#
                    ),
                    arm * 60
                )
            })
            .collect(),
        Shape::Leaf => concat!(
            r#"<path d="M24 4 C35 12 38 26 24 40 C10 26 13 12 24 4 Z"/>"#,
            r#"<path d="M23.2 38 L23.2 46 L24.8 46 L24.8 38 Z"/>"#
        )
        .into(),
        Shape::LeafVein => concat!(
            r#"<g stroke="black" stroke-width="1.1" stroke-linecap="round" fill="none">"#,
            r#"<path d="M24 8 L24 38"/><path d="M24 16 L18.5 12 M24 16 L29.5 12 M24 23 L17 18.5 M24 23 L31 18.5 M24 30 L18.5 26.5 M24 30 L29.5 26.5"/></g>"#
        )
        .into(),
        Shape::Moon => r#"<path d="M31 5 C20 6 12 14 12 24 C12 34.5 20 43 31 43 C35 43 38.5 42 41.5 40 C30.5 39 22.5 32 22.5 24 C22.5 16 30.5 9 41.5 8 C38.5 6 35 5 31 5 Z"/>"#.into(),
    }
}

impl Shape {
    /// Every shape's name as a theme writes it.
    pub(crate) fn names() -> impl Iterator<Item = String> {
        ALL.iter().map(|shape| {
            serde_json::to_value(shape)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        })
    }
}

/// The SVG source for a theme's own outline: path data on the same 48px
/// square, filled.
pub(crate) fn custom(path: &str) -> (SharedString, Vec<u8>) {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    (
        format!("lite-scene:{:016x}", hasher.finish()).into(),
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="48" height="48"><path fill-rule="evenodd" d="{path}"/></svg>"#
        )
        .into_bytes(),
    )
}

/// Whether `path` is plain SVG path data: commands, numbers and separators
/// only, so it can go straight into the markup.
pub(crate) fn valid_path(path: &str) -> bool {
    !path.trim().is_empty()
        && path.len() <= 8000
        && path.chars().all(|ch| ch.is_ascii_digit() || " ,.-+eE\n\t".contains(ch) || "MmLlHhVvCcSsQqTtAaZz".contains(ch))
}

/// A maple leaf: five pointed lobes with toothed edges, the stem notch at
/// the bottom.
fn maple(scale: f32) -> String {
    // (angle in degrees, reach) of each lobe tip.
    let lobes = [(-90f32, 1.), (-28., 0.92), (-152., 0.92), (28., 0.62), (152., 0.62)];
    let (cx, cy, reach) = (24., 28., 21. * scale);
    let steps = 180;
    let mut d = String::new();
    for step in 0..steps {
        let a = step as f32 / steps as f32 * TAU - std::f32::consts::PI;
        let mut r: f32 = 0.46;
        for (deg, strength) in lobes {
            let mut delta = (a - deg.to_radians()).abs();
            if delta > std::f32::consts::PI {
                delta = TAU - delta;
            }
            r = r.max(strength * (1. - delta / 0.95).max(0.).powf(0.85));
        }
        let teeth = 1. + 0.05 * (a * 24.).sin().max(0.);
        let r = reach * r * teeth;
        d += &format!(
            "{}{:.2} {:.2} ",
            if step == 0 { "M" } else { "L" },
            cx + a.cos() * r,
            cy + a.sin() * r
        );
    }
    d + "Z"
}

fn star() -> String {
    (0..10)
        .map(|point| {
            let a = point as f32 / 10. * TAU - std::f32::consts::FRAC_PI_2;
            let r = if point % 2 == 0 { 18. } else { 8.4 };
            format!("{:.2},{:.2}", 24. + a.cos() * r, 25.5 + a.sin() * r)
        })
        .collect::<Vec<_>>()
        .join(" ")
}
