//! The desktop as a little world for the pet: the taskbar edge of every
//! monitor is a floor, the visible top edge of every window is a ledge, and
//! the pet falls, bounces and lands under gravity. Pure geometry in physical
//! pixels; the Win32 side lives in `pet_windows`, behaviour in the app.
//!
//! The pet is tracked by its feet: the bottom-centre of the painted sprite.

/// Screen-space rectangle, `right`/`bottom` exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// What the pet stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ground {
    /// The work-area bottom of a monitor (the taskbar edge).
    Floor(usize),
    /// The top edge of a window (by handle).
    Window(isize),
}

/// A horizontal surface the pet can land on and walk along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ledge {
    pub ground: Ground,
    pub left: f32,
    pub right: f32,
    pub y: f32,
}

/// Visible stretches of each window's top edge. `windows` is in z-order,
/// topmost first; a stretch covered by a higher window is cut out, and what
/// is left must be at least `min_width` wide. Any window but a full-screen
/// one will do, even if part of her then pokes off the top of the screen.
pub fn window_ledges(windows: &[(isize, Rect)], screens: &[Rect], min_width: f32) -> Vec<Ledge> {
    let mut ledges = Vec::new();
    for (index, (id, rect)) in windows.iter().enumerate() {
        let y = rect.top;
        let Some(screen) = screens.iter().find(|screen| screen.contains(rect.left.max(screen.left) + 1., y.max(screen.top))) else {
            continue;
        };
        let full_screen = rect.left <= screen.left && rect.top <= screen.top && rect.right >= screen.right && rect.bottom >= screen.bottom;
        if full_screen || y < screen.top || y >= screen.bottom - 8. {
            continue;
        }
        let mut spans = vec![(rect.left.max(screen.left), rect.right.min(screen.right))];
        for (_, above) in &windows[..index] {
            // A higher window hides this edge where it covers the line just
            // above it (where the pet would stand).
            if above.top <= y - 2. && above.bottom > y - 2. {
                spans = spans
                    .into_iter()
                    .flat_map(|(left, right)| {
                        let mut out = Vec::new();
                        if above.left > left {
                            out.push((left, above.left.min(right)));
                        }
                        if above.right < right {
                            out.push((above.right.max(left), right));
                        }
                        out
                    })
                    .filter(|(left, right)| right > left)
                    .collect();
            }
        }
        ledges.extend(
            spans
                .into_iter()
                .filter(|(left, right)| right - left >= min_width)
                .map(|(left, right)| Ledge {
                    ground: Ground::Window(*id),
                    left,
                    right,
                    y,
                }),
        );
    }
    ledges
}

/// The floor of every monitor.
pub fn floors(screens: &[Rect]) -> Vec<Ledge> {
    screens
        .iter()
        .enumerate()
        .map(|(index, screen)| Ledge {
            ground: Ground::Floor(index),
            left: screen.left,
            right: screen.right,
            y: screen.bottom,
        })
        .collect()
}

/// A body in flight.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Body {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub ledge: Ledge,
    /// Downward speed at impact.
    pub impact: f32,
}

/// Gravity at 100% display scale, px/s².
pub const GRAVITY: f32 = 2600.;
/// Impacts faster than this (at 100%) leave the pet dizzy.
pub const DIZZY_IMPACT: f32 = 1500.;
const BOUNCE: f32 = 0.28;
const WALL_BOUNCE: f32 = 0.45;
const AIR_DRAG: f32 = 0.6;

/// Advance a falling body by `dt` seconds inside `bounds` (the union of
/// screens). Returns where it landed, if it did; a hard landing bounces once
/// before settling (the caller sees the first landing and decides).
pub fn fall(body: &mut Body, dt: f32, gravity: f32, ledges: &[Ledge], bounds: Rect, half_width: f32) -> Option<Landing> {
    let dt = dt.clamp(0., 0.05);
    let before = body.y;
    body.vy += gravity * dt;
    body.vx *= 1. - AIR_DRAG * dt;
    body.x += body.vx * dt;
    body.y += body.vy * dt;
    if body.x - half_width < bounds.left {
        body.x = bounds.left + half_width;
        body.vx = body.vx.abs() * WALL_BOUNCE;
    } else if body.x + half_width > bounds.right {
        body.x = bounds.right - half_width;
        body.vx = -body.vx.abs() * WALL_BOUNCE;
    }
    if body.vy < 0. && body.y < bounds.top + 1. {
        body.y = bounds.top + 1.;
        body.vy = 0.;
    }
    if body.vy <= 0. {
        return None;
    }
    // The highest ledge crossed this step, under the body's x.
    let landed = ledges
        .iter()
        .filter(|ledge| before <= ledge.y + 0.5 && body.y >= ledge.y && body.x >= ledge.left && body.x < ledge.right)
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .copied()
        .or_else(|| {
            // Fell past every ledge: catch on the lowest floor below.
            (body.y > bounds.bottom).then(|| Ledge {
                ground: Ground::Floor(usize::MAX),
                left: bounds.left,
                right: bounds.right,
                y: bounds.bottom,
            })
        })?;
    let impact = body.vy;
    body.y = landed.y;
    if impact > gravity * 0.35 {
        body.vy = -impact * BOUNCE;
        body.vx *= 0.6;
    } else {
        body.vy = 0.;
        body.vx = 0.;
    }
    Some(Landing { ledge: landed, impact })
}

/// Launch velocity for a hop from `from` to `to` (feet positions) that rises
/// `lift` above the higher of the two. Returns (vx, vy, seconds).
pub fn hop(from: (f32, f32), to: (f32, f32), gravity: f32, lift: f32) -> (f32, f32, f32) {
    let apex = from.1.min(to.1) - lift.max(1.);
    let up = from.1 - apex;
    let down = to.1 - apex;
    let vy = -(2. * gravity * up).sqrt();
    let time = (2. * up / gravity).sqrt() + (2. * down.max(0.) / gravity).sqrt();
    // Air drag slows her sideways on the way: start fast enough to arrive.
    let time = time.max(0.05);
    let vx = (to.0 - from.0) * AIR_DRAG / (1. - (-AIR_DRAG * time).exp());
    (vx, vy, time)
}

/// Velocity of a fling from recent cursor samples `(t seconds, x, y)`,
/// oldest first, over roughly the last `window` seconds.
pub fn fling(samples: &[(f64, f32, f32)], window: f64) -> (f32, f32) {
    let Some(&(t1, x1, y1)) = samples.last() else { return (0., 0.) };
    let Some(&(t0, x0, y0)) = samples.iter().find(|(t, ..)| t1 - t <= window) else { return (0., 0.) };
    let dt = (t1 - t0) as f32;
    if dt < 0.008 {
        return (0., 0.);
    }
    ((x1 - x0) / dt, (y1 - y0) / dt)
}

/// The ledge under a point (feet), if any: the highest one at or just below.
pub fn ledge_under(ledges: &[Ledge], x: f32, y: f32, tolerance: f32) -> Option<Ledge> {
    ledges
        .iter()
        .filter(|ledge| x >= ledge.left && x < ledge.right && ledge.y >= y - tolerance)
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: f32, top: f32, right: f32, bottom: f32) -> Rect {
        Rect { left, top, right, bottom }
    }

    const SCREEN: Rect = Rect { left: 0., top: 0., right: 1920., bottom: 1040. };

    #[test]
    fn a_higher_window_hides_part_of_a_ledge() {
        let windows = [(1, rect(300., 100., 700., 500.)), (2, rect(100., 300., 1000., 900.))];
        let ledges = window_ledges(&windows, &[SCREEN], 60.);
        let lower: Vec<_> = ledges.iter().filter(|ledge| ledge.ground == Ground::Window(2)).collect();
        assert_eq!(lower.len(), 2);
        assert_eq!((lower[0].left, lower[0].right), (100., 300.));
        assert_eq!((lower[1].left, lower[1].right), (700., 1000.));
    }

    #[test]
    fn full_screen_windows_have_no_ledge() {
        let windows = [(1, rect(0., 0., 1920., 1040.))];
        assert!(window_ledges(&windows, &[SCREEN], 60.).is_empty());
    }

    #[test]
    fn a_dropped_body_lands_on_the_ledge_below() {
        let ledges = [
            Ledge { ground: Ground::Window(7), left: 100., right: 600., y: 500. },
            Ledge { ground: Ground::Floor(0), left: 0., right: 1920., y: 1040. },
        ];
        let mut body = Body { x: 300., y: 200., ..Default::default() };
        let mut landed = None;
        for _ in 0..200 {
            if let Some(landing) = fall(&mut body, 0.016, GRAVITY, &ledges, SCREEN, 40.) {
                landed = Some(landing);
                break;
            }
        }
        assert_eq!(landed.unwrap().ledge.ground, Ground::Window(7));
        assert_eq!(body.y, 500.);
    }

    #[test]
    fn walls_bounce_and_the_floor_catches_everything() {
        let ledges = floors(&[SCREEN]);
        let mut body = Body { x: 1900., y: 100., vx: 3000., vy: -500. };
        let mut landed = None;
        for _ in 0..400 {
            if let Some(landing) = fall(&mut body, 0.016, GRAVITY, &ledges, SCREEN, 40.) {
                landed = Some(landing);
                break;
            }
        }
        assert!(body.x <= SCREEN.right - 40.);
        assert!(landed.unwrap().impact > DIZZY_IMPACT);
    }

    #[test]
    fn a_hop_reaches_its_target() {
        let (vx, vy, time) = hop((100., 1000.), (400., 700.), GRAVITY, 60.);
        assert!(vy < 0.);
        let mut body = Body { x: 100., y: 1000., vx, vy };
        let mut t = 0.;
        while t < time - 1e-3 {
            let dt = 0.004f32.min(time - t);
            body.vy += GRAVITY * dt;
            body.vx *= 1. - AIR_DRAG * dt;
            body.x += body.vx * dt;
            body.y += body.vy * dt;
            t += dt;
        }
        assert!((body.x - 400.).abs() < 3., "{}", body.x);
        assert!((body.y - 700.).abs() < 8., "{}", body.y);
    }

    #[test]
    fn a_fling_measures_recent_motion() {
        let samples = [(0.0, 0., 0.), (0.9, 10., 0.), (1.0, 110., -50.)];
        let (vx, vy) = fling(&samples, 0.12);
        assert!((vx - 1000.).abs() < 1.);
        assert!((vy + 500.).abs() < 1.);
        assert_eq!(fling(&[(0.0, 5., 5.)], 0.1), (0., 0.));
    }

    #[test]
    fn the_ledge_under_the_feet_is_the_nearest_below() {
        let ledges = [
            Ledge { ground: Ground::Window(1), left: 0., right: 500., y: 400. },
            Ledge { ground: Ground::Floor(0), left: 0., right: 1920., y: 1040. },
        ];
        assert_eq!(ledge_under(&ledges, 100., 399., 4.).unwrap().ground, Ground::Window(1));
        assert_eq!(ledge_under(&ledges, 900., 399., 4.).unwrap().ground, Ground::Floor(0));
    }
}
