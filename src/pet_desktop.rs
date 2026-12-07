//! The pet loose on the desktop (desktop placement, Windows): it stands on
//! the taskbar or on top of windows, rides along when a window moves, falls
//! when it closes, can be thrown, hops between windows, climbs their sides,
//! hangs from the top of the screen, peeks out from behind the active window,
//! (optionally) pushes a small window, and walks over to say hi to a resting
//! cursor. Physics and geometry are in `pet_world`; Win32 in `pet_windows`.

#[path = "pet_desktop/performance.rs"]
mod performance;
use crate::i18n::text as tr;

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use gpui::Context;

use crate::{
    i18n::is_english,
    pet::PetState,
    pet_roam::{self, Rng},
    pet_windows::{self, Win},
    pet_world::{self, Body, Ground, Ledge, Rect},
};

use super::{Desktop, pet_controller::{Beat, BubbleKind}};

/// How often windows and monitors are re-read.
const SCAN_EVERY: Duration = Duration::from_millis(300);
const CLIMB_SPEED: f32 = 70.;
const PUSH_SPEED: f32 = 55.;
const DIZZY: Duration = Duration::from_millis(2300);
/// The cursor counts as resting after this long without moving.
/// Peeking rhythm, seconds: duck behind first, then each head-out cycle,
/// then come out. `PEEK_SHOW` is how much of her height shows at the peak
/// of a peek over the taskbar.
const PEEK_DUCK: f32 = 0.45;
const PEEK_CYCLE: f32 = 2.6;
const PEEK_EXIT: f32 = 0.5;
const PEEK_SHOW: f32 = 0.4;

/// How much of her (a share of her width) the `round`th head-out of a peek
/// shows: 20–60%, different every time. `seed` varies it between peeks.
fn peek_share(round: u32, seed: f32) -> f32 {
    0.2 + 0.4 * ((round as f32 + 1.) * 0.618_034 + seed * 0.013).fract()
}
/// Sitting on a window's top edge: how far below the edge her feet hang, as
/// a share of her painted height (the seat sits on the edge, legs dangle
/// in front of the window).
const SIT_SINK: f32 = 0.32;
const CURSOR_REST: Duration = Duration::from_secs(3);
/// Away from the pet this long, the cursor coming close gets a wave.
const GREET_AFTER: Duration = Duration::from_secs(90);

/// What to draw this tick when the world decides.
pub(super) struct Pose {
    pub row: usize,
    /// Real frames in the row (learned rows know theirs).
    pub frames: Option<u32>,
    /// Moving on screen: ticks at display rate.
    pub moving: bool,
    /// Frame-time multiplier.
    pub pace: f32,
    /// Hold this frame instead of looping.
    pub hold: Option<u32>,
}

/// A desktop game the owner can preview from Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Play {
    Windows,
    Climb,
    Peek,
    Taskbar,
    Push,
    Chase,
    Prank,
    Typing,
    Music,
    Quiet,
    System,
}

enum AfterLanding {
    Desktop(Play),
    Action { name: String, look: String, member: Option<String> },
}

#[derive(Clone, Copy, PartialEq)]
enum Next {
    Rest,
    Hop(f32, f32),
    /// Climb the wall at x (wall on the pet's right when `right`) up to
    /// `top`, then step onto the window `onto` (or hang when None).
    Climb { wall: f32, right: bool, top: f32, onto: Option<isize> },
    Peek { target: isize, left_edge: bool },
    /// Sink behind the taskbar and peek over its edge.
    PeekBelow,
    /// On a window's top: sink into it and peek out of one of its edges.
    Lurk { target: isize },
    /// Hop onto a window's top at (x, y), then lurk in it.
    HopInto { x: f32, y: f32, target: isize },
    /// Palms on the window's edge facing `dir`; `pull`: walk backwards
    /// and drag it back on screen instead.
    Push { target: isize, dir: f32, pull: bool },
    /// Walk up an invisible slope to (x, y) beside a window that hangs
    /// above her, then push it.
    RampPush { target: isize, dir: f32, pull: bool, x: f32, y: f32 },
    Greet,
    Prank,
}

#[derive(Clone, Copy)]
struct Walk {
    to: f32,
    then: Next,
    /// Carrying the cursor along.
    carry: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Mode {
    /// Just placed: find the ground under the feet.
    #[default]
    Settle,
    Grounded,
    Falling,
    Held,
    Climbing { wall: f32, right: bool, top: f32, onto: Option<isize> },
    Hanging { until: Instant, right: bool },
    /// Hidden behind `target` (a window, or the taskbar when `below`),
    /// popping her head out and ducking back a few times.
    /// `ground`: her feet where she slipped in; `drop`: where she peeks, as
    /// feet below the window's top.
    Peeking { target: isize, started: Instant, cycles: u32, edge: f32, left_edge: bool, below: bool, ground: f32, drop: f32 },
    /// `pull`: the push pose, walking backwards and dragging it along.
    Pushing { target: isize, until: Instant, dir: f32, pull: bool, carried: f32 },
    /// Sunk into a window from its top (at `entry` from its left), peeking
    /// out at `spot` a few times, then back up where she went in.
    Lurking { target: isize, started: Instant, cycles: u32, entry: f32, spot: Spot },
    /// Walking up a slope through the air to push a window from its side.
    Ramp { from: (f32, f32), to: (f32, f32), started: Instant, secs: f32, target: isize, dir: f32, pull: bool },
}

/// The part of the screen where she may show (physical px): peeking from
/// behind a window or the taskbar just stops drawing her past its edge, so
/// no window stacking is involved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Clip {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Clip {
    const ALL: Clip = Clip { left: f32::NEG_INFINITY, right: f32::INFINITY, top: f32::NEG_INFINITY, bottom: f32::INFINITY };
    /// Entirely out of sight.
    const NONE: Clip = Clip { left: 0., right: 0., top: 0., bottom: 0. };
}

/// Where she peeks out of a window she is hiding in. Side: feet `drop`
/// below its top; top and bottom: `along` from its left.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Side { left: bool, drop: f32 },
    Top { along: f32 },
    Bottom { along: f32 },
}

#[derive(Default)]
pub(super) struct World {
    /// Something on screen is moving: the frame pump should run.
    pub moving: bool,
    mode: Mode,
    body: Body,
    ground: Option<Ground>,
    /// Last seen frame of the window being stood on.
    anchor: Option<Rect>,
    ledges: Vec<Ledge>,
    buddy_ledges: Vec<Ledge>,
    wins: Vec<Win>,
    /// (work area, whole monitor) per display.
    screens: Vec<(Rect, Rect)>,
    scanned: Option<Instant>,
    last: Option<Instant>,
    rest_until: Option<Instant>,
    walk: Option<Walk>,
    performance: Option<performance::Performance>,
    learning: Option<(performance::Drawing, performance::Performance)>,
    cursor_rest_fired: bool,
    rng: Rng,
    facing_left: bool,
    /// Cursor samples while held, for the throw: (seconds, x, y).
    samples: VecDeque<(f64, f32, f32)>,
    epoch: Option<Instant>,
    dizzy_until: Option<Instant>,
    dizzy_pending: bool,
    thrown: bool,
    /// While peeking: the part of her that shows (screen px); the rest is
    /// behind the window or taskbar and simply not drawn.
    pub clip: Option<Clip>,
    /// What to do once she lands on this window (a game that starts on top).
    on_land: Option<(isize, Next)>,
    /// A game the owner asked for while she was in the air.
    queued_play: Option<AfterLanding>,
    pub hidden: bool,
    /// Hide for a moment (previewing "hide in full screen").
    pub hide_until: Option<Instant>,
    cursor: Option<(f32, f32)>,
    cursor_still: Option<Instant>,
    cursor_away: Option<Instant>,
    cursor_near: bool,
    /// How far she is drawn below her feet line: sitting on a window edge.
    sink: f32,
    /// A game the owner asked for ("try it") is on its way: nothing else
    /// (typing, work state, emotes) interrupts the walk there.
    showing_until: Option<Instant>,
}

/// Pet size and footing in physical pixels.
#[derive(Clone, Copy)]
struct Metrics {
    w: f32,
    h: f32,
    /// Empty rows under the feet.
    gap: f32,
    /// Half the painted body width.
    half: f32,
    /// Display scale (physical pixels per logical).
    scale: f32,
}

impl Desktop {
    pub(super) fn pet_world_active(&self) -> bool {
        self.pet_overlay_active() && super::pet_view::native::PHYSICAL && self.pet.art.is_some()
    }

    fn pet_world_metrics(&self) -> Option<Metrics> {
        let overlay = self.pet.view.overlay.as_ref()?;
        let art = self.pet.art.as_ref()?;
        let (w, h) = self.pet.size();
        let scale = overlay.scale;
        Some(Metrics {
            w: w * scale,
            h: h * scale,
            gap: art.foot_gap * h * scale,
            half: (art.body_half * w * scale).max(8.),
            scale,
        })
    }

    fn pet_feet(&self, metrics: Metrics) -> Option<(f32, f32)> {
        let [x, y] = self.settings.display.pet.desktop_spot?;
        Some((x + metrics.w / 2., y + metrics.h - metrics.gap - self.pet.world.sink))
    }

    fn pet_place_feet(&mut self, x: f32, y: f32, metrics: Metrics, cx: &mut Context<Self>) {
        self.pet.world.body.x = x;
        self.pet.world.body.y = y;
        self.settings.display.pet.desktop_spot = Some([x - metrics.w / 2., y + self.pet.world.sink - (metrics.h - metrics.gap)]);
        self.pet_layout_overlay(cx);
    }

    fn pet_world_scan(&mut self, metrics: Metrics, now: Instant) {
        if self.pet.world.scanned.is_some_and(|at| now.duration_since(at) < SCAN_EVERY) {
            return;
        }
        let main_width = metrics.half * 2.6;
        let buddy_width = self.pet_buddy_frame().map(|f| f.half_width * f.size * metrics.scale * 2.6);
        let wins=pet_windows::windows(self.pet_window_handles());
        let world = &mut self.pet.world;
        world.scanned = Some(now);
        world.screens = pet_windows::screens();
        world.wins = wins;
        let works: Vec<Rect> = world.screens.iter().map(|(work, _)| *work).collect();
        let monitors: Vec<Rect> = world.screens.iter().map(|(_, monitor)| *monitor).collect();
        let mut ledges = pet_world::floors(&works);
        // Window tops to stand on (and to peek from).
        if self.settings.display.pet.play.windows || self.settings.display.pet.play.peek {
            let rects: Vec<(isize, Rect)> = world.wins.iter().map(|win| (win.id, win.rect)).collect();
            ledges.extend(pet_world::window_ledges(&rects, &monitors, buddy_width.unwrap_or(main_width).min(main_width)));
        }
        world.buddy_ledges.clear();
        if let Some(width) = buddy_width {
            world.buddy_ledges.extend(ledges.iter().copied().filter(|l| matches!(l.ground, Ground::Floor(_)) || l.right - l.left >= width));
            ledges.retain(|l| matches!(l.ground, Ground::Floor(_)) || l.right - l.left >= main_width);
        }
        world.ledges = ledges;
    }

    /// Check the visible seam alongside her sprite. Include the distance of
    /// the next nudge so she stops before the contact slides behind a window.
    fn pet_push_edge_visible(&self, id: isize, rect: Rect, dir: f32, feet: f32, dx: f32, metrics: Metrics) -> bool {
        let edge = if dir > 0. { rect.left } else { rect.right };
        let body = metrics.h - metrics.gap;
        let palms = feet - body * 0.525;
        if palms < rect.top || palms >= rect.bottom { return false; }
        let band = Rect {
            left: edge + dx.min(0.) - 1.,
            right: edge + dx.max(0.) + 1.,
            top: (feet - body).max(rect.top),
            bottom: feet.min(rect.bottom),
        };
        self.pet.world.screens.iter().any(|(work, _)| {
            band.left >= work.left && band.right <= work.right && band.top >= work.top && band.bottom <= work.bottom
        }) && pet_windows::exposed(id, band, self.pet_window_handles())
    }

    fn pet_push_stand(&self, rect: Rect, dir: f32, pull: bool, metrics: Metrics) -> f32 {
        let edge = if dir > 0. { rect.left } else { rect.right };
        let pose = if pull && self.pet.move_rows.contains_key("pull") { "pull" } else { "push" };
        self.pet_edge_x(pose, dir < 0., edge, metrics).unwrap_or(edge - dir * metrics.half)
    }

    fn pet_finish_push(&mut self, now: Instant) {
        if self.pet.world.ground.is_none() {
            self.pet_world_fall(None);
        } else {
            self.pet.world.mode = Mode::Grounded;
            self.pet_rest_a_while(now);
        }
    }

    pub(super) fn pet_buddy_scene(&self) -> (&[Ledge], Rect, Body, Option<Ground>) {
        let world = &self.pet.world;
        let ledges = if world.buddy_ledges.is_empty() { &world.ledges } else { &world.buddy_ledges };
        (ledges, self.pet_world_bounds(), world.body, world.ground)
    }

    fn pet_world_bounds(&self) -> Rect {
        self.pet.world.screens.iter().fold(Rect::default(), |acc, (work, _)| {
            if acc.width() <= 0. {
                *work
            } else {
                Rect {
                    left: acc.left.min(work.left),
                    top: acc.top.min(work.top),
                    right: acc.right.max(work.right),
                    bottom: acc.bottom.max(work.bottom),
                }
            }
        })
    }

    /// The pose for a named move: learned (mirrored when facing left), else
    /// the built-in fallback.
    pub(super) fn pet_pose(&self, name: &str, left: bool, fallback: PetState) -> Pose {
        let learned = if !self.pet_pose_available(name) { None } else if left {
            self.pet.move_rows.get(&format!("{name}~")).or_else(|| self.pet.move_rows.get(name))
        } else {
            self.pet.move_rows.get(name)
        };
        match learned {
            Some((row, frames)) => Pose { row: *row, frames: Some(*frames), moving: false, pace: 1., hold: None },
            None => {
                let row = self.pet.layout.state_row(fallback);
                Pose { row, frames: None, moving: false, pace: 1., hold: None }
            }
        }
    }

    fn pet_run_pose(&self, left: bool) -> Pose {
        let layout = &self.pet.layout;
        let row = layout
            .row_index(if left { "running-left" } else { "running-right" })
            .unwrap_or_else(|| layout.state_row(PetState::Run));
        Pose { row, frames: None, moving: true, pace: 0.65, hold: None }
    }

    /// Start of a drag on the desktop: the pet is lifted.
    pub(super) fn pet_world_lift(&mut self) {
        self.pet.care.queued_emote = None;
        self.pet_want_pose("held");
        let world = &mut self.pet.world;
        world.mode = Mode::Held;
        world.performance = None;
        world.queued_play = None;
        world.on_land = None;
        world.showing_until = None;
        world.walk = None;
        world.samples.clear();
        world.clip = None;
    }

    pub(super) fn pet_world_drag_sample(&mut self, x: f32, y: f32) {
        let world = &mut self.pet.world;
        let epoch = *world.epoch.get_or_insert_with(Instant::now);
        world.samples.push_back((epoch.elapsed().as_secs_f64(), x, y));
        while world.samples.len() > 12 {
            world.samples.pop_front();
        }
    }

    /// End of a drag: let go, with the throw the cursor gave her.
    pub(super) fn pet_world_drop(&mut self) {
        let Some(metrics) = self.pet_world_metrics() else { return };
        let samples: Vec<_> = self.pet.world.samples.drain(..).collect();
        let (vx, vy) = pet_world::fling(&samples, 0.09);
        let cap = 4200. * metrics.scale;
        let speed = (vx * vx + vy * vy).sqrt();
        let factor = if speed > cap { cap / speed } else { 1. };
        let Some((x, y)) = self.pet_feet(metrics) else { return };
        let world = &mut self.pet.world;
        world.body = Body { x, y, vx: vx * factor, vy: vy * factor };
        world.thrown = speed > 700. * metrics.scale;
        world.mode = Mode::Falling;
        world.ground = None;
        world.last = Some(Instant::now());
    }

    fn pet_world_fall(&mut self, bubble: Option<&'static str>) {
        let world = &mut self.pet.world;
        world.mode = Mode::Falling;
        world.ground = None;
        world.walk = None;
        world.body.vx = 0.;
        world.body.vy = 0.;
        if let Some(text) = bubble {
            self.pet_say(text.to_owned(), None, BubbleKind::Info);
        }
    }

    /// One step of desktop life. Returns the pose to draw when the world has
    /// an opinion (moving, climbing, falling…), None to show the work state.
    pub(super) fn pet_world_step(&mut self, state: PetState, now: Instant, cx: &mut Context<Self>) -> Option<Pose> {
        let metrics = self.pet_world_metrics()?;
        let dt = self
            .pet
            .world
            .last
            .replace(now)
            .map_or(0., |last| now.duration_since(last).as_secs_f32())
            .min(0.05);
        self.pet_world_scan(metrics, now);
        self.pet_world_cursor(metrics, now);
        self.pet.world.moving = false;
        if self.pet_world_quiet(metrics, cx) {
            self.pet.world.performance = None;
            return None;
        }
        if self.pet.world.performance.as_ref().is_some_and(|run| run.needs_companion)
            && !self.pet_companion_present() {
            self.pet_stop_routine();
            self.pet_world_interrupt(cx);
        }
        let gravity = pet_world::GRAVITY * metrics.scale;
        if self.pet.world.mode != Mode::Grounded {
            self.pet.world.sink = 0.;
        }
        match self.pet.world.mode {
            Mode::Held => {
                return Some(self.pet_pose("held", false, PetState::Wave));
            }
            Mode::Settle => {
                let (x, y) = self.pet_feet(metrics)?;
                self.pet.world.body = Body { x, y, ..Default::default() };
                match pet_world::ledge_under(&self.pet.world.ledges, x, y, 6. * metrics.scale) {
                    Some(ledge) if (ledge.y - y).abs() <= 6. * metrics.scale => {
                        self.pet_land(ledge, metrics, cx);
                    }
                    _ => self.pet.world.mode = Mode::Falling,
                }
                return None;
            }
            Mode::Falling => {
                let bounds = self.pet_world_bounds();
                let world = &mut self.pet.world;
                let landing = pet_world::fall(&mut world.body, dt, gravity, &world.ledges, bounds, metrics.half);
                let (x, y, rising) = (world.body.x, world.body.y, world.body.vy < 0.);
                if let Some(landing) = landing {
                    if landing.impact > pet_world::DIZZY_IMPACT * metrics.scale {
                        world.dizzy_pending = true;
                    }
                    if world.body.vy == 0. {
                        self.pet_place_feet(x, y, metrics, cx);
                        let ledge = if landing.ledge.ground == Ground::Floor(usize::MAX) {
                            pet_world::ledge_under(&self.pet.world.ledges, x, y, 2.).unwrap_or(landing.ledge)
                        } else {
                            landing.ledge
                        };
                        self.pet_land(ledge, metrics, cx);
                        return None;
                    }
                }
                self.pet_place_feet(x, y, metrics, cx);
                self.pet.world.moving = true;
                let left = self.pet.world.body.vx < 0.;
                let mut pose = if rising {
                    self.pet_pose("jump", left, PetState::Jump)
                } else {
                    self.pet_pose("fall", left, PetState::Jump)
                };
                pose.moving = true;
                return Some(pose);
            }
            Mode::Climbing { wall, right, top, onto } => {
                let world = &mut self.pet.world;
                world.body.y -= CLIMB_SPEED * metrics.scale * dt;
                // Hands and feet on the wall (the screen edge or a window's side).
                let x = self.pet_edge_x("climb", !right, wall, metrics).unwrap_or(if right { wall - metrics.half } else { wall + metrics.half });
                let world = &mut self.pet.world;
                world.body.x = x;
                let (x, y) = (world.body.x, world.body.y);
                let head = y - (metrics.h - metrics.gap);
                let screen_top = self
                    .pet
                    .world
                    .screens
                    .iter()
                    .find(|(_, monitor)| monitor.contains(x, (y - 1.).max(monitor.top)))
                    .map_or(0., |(_, monitor)| monitor.top);
                if y <= top {
                    // Over the edge and onto the window.
                    let step = if right { wall + metrics.half + 4. } else { wall - metrics.half - 4. };
                    self.pet_place_feet(step, top, metrics, cx);
                    let ledge = onto.and_then(|id| {
                        self.pet.world.ledges.iter().find(|ledge| ledge.ground == Ground::Window(id) && step >= ledge.left && step < ledge.right).copied()
                    });
                    match ledge {
                        Some(ledge) => self.pet_land(ledge, metrics, cx),
                        None => self.pet_world_fall(None),
                    }
                    return None;
                }
                if head <= screen_top + 2. {
                    let until = now + Duration::from_millis(3500 + (self.pet.world.rng.next() * 4000.) as u64);
                    self.pet.world.mode = Mode::Hanging { until, right };
                    self.pet_want_pose("hang");
                    self.pet_want_guide("hang");
                    // Hands on the very top of the screen.
                    let feet = self.pet_seat_above_feet("hang", metrics).map_or(screen_top + metrics.h - metrics.gap, |above| screen_top + above);
                    self.pet_place_feet(x, feet, metrics, cx);
                    return Some(self.pet_pose("hang", !right, PetState::Wave));
                }
                self.pet_place_feet(x, y, metrics, cx);
                self.pet.world.moving = true;
                self.pet_want_guide("climb");
                // Until she has learned to climb, arms up (waving) reads better than
                // running up a wall.
                let mut pose = self.pet_pose("climb", !right, PetState::Wave);
                pose.moving = true;
                pose.pace = 0.9;
                return Some(pose);
            }
            Mode::Hanging { until, right } => {
                if now >= until || state != PetState::Idle {
                    self.pet_world_fall(None);
                    return None;
                }
                return Some(self.pet_pose("hang", !right, PetState::Wave));
            }
            Mode::Peeking { target, started, cycles, edge: _, left_edge, below, ground, drop } => {
                let gone = !below && pet_windows::window(target).is_none();
                let elapsed = now.duration_since(started).as_secs_f32();
                let ease = |t: f32| {
                    let t = t.clamp(0., 1.);
                    t * t * (3. - 2. * t)
                };
                if !below {
                    // Behind the window: slip in at her own level, rise unseen
                    // to where she'll peek along the edge, lean her head out
                    // (the corner line on the window's edge) and duck back a
                    // few times, then go back down and walk out.
                    let Some(rect) = pet_windows::window(target) else {
                        self.pet_unclip();
                        self.pet_world_fall(None);
                        return None;
                    };
                    let edge = if left_edge { rect.left } else { rect.right };
                    let out = if left_edge { -1. } else { 1. };
                    // Only the side out past the window's edge shows.
                    self.pet.world.clip = Some(if left_edge {
                        Clip { right: edge, ..Clip::ALL }
                    } else {
                        Clip { left: edge, ..Clip::ALL }
                    });
                    let x_out = edge + out * (metrics.half + 2.);
                    let x_hidden = edge - out * (metrics.half * 1.3 + 4.);
                    let drawn = self.pet_has_peek();
                    let peek_y = (rect.top + drop).min(rect.bottom).max(rect.top + metrics.h - metrics.gap);
                    let speed = pet_roam::WALK_SPEED * metrics.scale;
                    let walk = ((x_out - x_hidden).abs() / speed).max(PEEK_DUCK);
                    let rise = ((peek_y - ground).abs() / (speed * 2.5)).max(0.1);
                    let total = (walk + rise) * 2. + cycles as f32 * PEEK_CYCLE;
                    // Work going on in a session doesn't cut a game short; opening her menu does.
                let interrupted = self.pet_ui_busy();
                    if elapsed >= total || interrupted {
                        self.pet_unclip();
                        self.pet_place_feet(x_out, ground, metrics, cx);
                        self.pet.world.mode = Mode::Grounded;
                        let away = out * metrics.w * 0.8;
                        self.pet.world.walk = Some(Walk { to: x_out + away, then: Next::Rest, carry: false });
                        return None;
                    }
                    self.pet.world.moving = true;
                    let leaving = total - walk;
                    if elapsed < walk || elapsed >= leaving {
                        let going_in = elapsed < walk;
                        let t = if going_in { elapsed / walk } else { (elapsed - leaving) / walk };
                        let (from, to) = if going_in { (x_out, x_hidden) } else { (x_hidden, x_out) };
                        self.pet_place_feet(from + (to - from) * t.clamp(0., 1.), ground, metrics, cx);
                        // Facing into the hiding place, then back out.
                        return Some(self.pet_run_pose(if going_in { out > 0. } else { out < 0. }));
                    }
                    let mut pose = self.pet_pose(if drawn { "peek" } else { "" }, left_edge, PetState::Idle);
                    pose.moving = true;
                    if !drawn {
                        // No usable peek drawing: her standing frame, eyes open.
                        pose.hold = Some(self.pet.art.as_ref().and_then(|art| art.blink).map_or(0, |(open, _)| open));
                    }
                    let up_end = walk + rise;
                    let down_start = leaving - rise;
                    if elapsed < up_end || elapsed >= down_start {
                        // Out of sight behind the window: up to the spot, or back down.
                        let t = if elapsed < up_end { (elapsed - walk) / rise } else { 1. - (elapsed - down_start) / rise };
                        self.pet_place_feet(x_hidden, ground + (peek_y - ground) * t.clamp(0., 1.), metrics, cx);
                        return Some(pose);
                    }
                    let phase = ((elapsed - up_end) % PEEK_CYCLE) / PEEK_CYCLE;
                    let share = peek_share(((elapsed - up_end) / PEEK_CYCLE) as u32, drop);
                    // Her peek drawing leans her head out; her standing frame
                    // shows the same share of her width.
                    let x_peek = self
                        .pet_peek_x(left_edge, edge, share, metrics)
                        .unwrap_or(edge + out * metrics.half * (2. * share - 1.));
                    let lean = if phase < 0.18 {
                        ease(phase / 0.18)
                    } else if phase < 0.62 {
                        1.
                    } else if phase < 0.78 {
                        1. - ease((phase - 0.62) / 0.16)
                    } else {
                        0.
                    };
                    self.pet_place_feet(x_hidden + (x_peek - x_hidden) * lean, peek_y, metrics, cx);
                    return Some(pose);
                }
                let total = PEEK_DUCK + cycles as f32 * PEEK_CYCLE + PEEK_EXIT;
                let interrupted = gone || self.pet_ui_busy();
                let floor = self.pet_floor_under(self.pet.world.body.x).unwrap_or(self.pet.world.body.y);
                // Only what rises above the taskbar shows.
                self.pet.world.clip = Some(Clip { bottom: floor, ..Clip::ALL });
                if elapsed >= total || interrupted {
                    self.pet_unclip();
                    let x = self.pet.world.body.x;
                    self.pet_place_feet(x, floor, metrics, cx);
                    self.pet.world.mode = Mode::Grounded;
                    self.pet_rest_a_while(now);
                    return None;
                }
                // Behind the taskbar: how much of her shows. Ducks in first,
                // pops her head up, holds, ducks back; finally comes all the way out.
                let shown = if elapsed < PEEK_DUCK {
                    0.5 * (1. - ease(elapsed / PEEK_DUCK))
                } else if elapsed >= total - PEEK_EXIT {
                    PEEK_SHOW + (1. - PEEK_SHOW) * ease((elapsed - (total - PEEK_EXIT)) / PEEK_EXIT)
                } else {
                    let phase = ((elapsed - PEEK_DUCK) % PEEK_CYCLE) / PEEK_CYCLE;
                    PEEK_SHOW
                        * if phase < 0.18 {
                            ease(phase / 0.18)
                        } else if phase < 0.62 {
                            1.
                        } else if phase < 0.78 {
                            1. - ease((phase - 0.62) / 0.16)
                        } else {
                            0.
                        }
                };
                let feet = floor + (1. - shown) * (metrics.h - metrics.gap);
                let x = self.pet.world.body.x;
                self.pet_place_feet(x, feet, metrics, cx);
                self.pet.world.moving = true;
                let mut pose = self.pet_pose("peek_up", false, PetState::Idle);
                pose.moving = true;
                // Her standing frame, eyes open.
                pose.hold = Some(self.pet.art.as_ref().and_then(|art| art.blink).map_or(0, |(open, _)| open));
                return Some(pose);
            }
            Mode::Lurking { target, started, cycles, entry, spot } => {
                let Some(rect) = pet_windows::window(target) else {
                    // The window went away with her inside: out she drops.
                    self.pet_unclip();
                    self.pet_world_fall(None);
                    return None;
                };
                let body = metrics.h - metrics.gap;
                let half = metrics.half;
                let ease = |t: f32| {
                    let t = t.clamp(0., 1.);
                    t * t * (3. - 2. * t)
                };
                // Where she goes in (and comes back out), standing on the top.
                let door = (rect.left + entry, rect.top);
                let sunk = (door.0, rect.top + body + 4.);
                // Hidden spot by the edge she'll peek from, the peek itself, and
                // the part of the screen she shows in while she does.
                // `show` is all of her out (scaled down each peek to 20–60% of her),
                // or, `fixed`, the one place a drawing puts her (a peek or hang pose).
                let (hide, show, clip, fixed) = match spot {
                    Spot::Side { left, drop } => {
                        let edge = if left { rect.left } else { rect.right };
                        let out = if left { -1. } else { 1. };
                        let y = (rect.top + drop).min(rect.bottom);
                        let clip = if left { Clip { right: edge, ..Clip::ALL } } else { Clip { left: edge, ..Clip::ALL } };
                        ((edge - out * (half * 1.3 + 4.), y), (edge + out * (half * 1.3 + 4.), y), clip, false)
                    }
                    Spot::Top { along } => {
                        let x = rect.left + along;
                        ((x, rect.top + body + 4.), (x, rect.top), Clip { bottom: rect.top, ..Clip::ALL }, false)
                    }
                    Spot::Bottom { along } => {
                        let x = rect.left + along;
                        let grip = self.pet_seat_above_feet("hang", metrics).unwrap_or(body);
                        // Hanging from the bottom edge by her hands.
                        ((x, rect.bottom - 2.), (x, rect.bottom + grip), Clip { top: rect.bottom, ..Clip::ALL }, true)
                    }
                };
                let speed = pet_roam::WALK_SPEED * metrics.scale * 3.;
                let travel = (((hide.0 - sunk.0).powi(2) + (hide.1 - sunk.1).powi(2)).sqrt() / speed).max(0.2);
                let total = PEEK_DUCK * 2. + travel * 2. + cycles as f32 * PEEK_CYCLE;
                let elapsed = now.duration_since(started).as_secs_f32();
                // Work going on in a session doesn't cut a game short; opening her menu does.
                let interrupted = self.pet_ui_busy();
                if elapsed >= total || interrupted {
                    // Back up on top of the window, all of her showing.
                    self.pet_unclip();
                    self.pet_place_feet(door.0, door.1, metrics, cx);
                    let world = &mut self.pet.world;
                    world.mode = Mode::Grounded;
                    world.ground = Some(Ground::Window(target));
                    world.anchor = Some(rect);
                    self.pet_rest_a_while(now);
                    return None;
                }
                self.pet.world.moving = true;
                let stand = {
                    let mut pose = self.pet_pose("", false, PetState::Idle);
                    pose.hold = Some(self.pet.art.as_ref().and_then(|art| art.blink).map_or(0, |(open, _)| open));
                    pose.moving = true;
                    pose
                };
                let lerp = |a: (f32, f32), b: (f32, f32), t: f32| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                let sink_end = PEEK_DUCK;
                let there = sink_end + travel;
                let back = total - PEEK_DUCK - travel;
                let rise = total - PEEK_DUCK;
                let (at, clip, pose) = if elapsed < sink_end {
                    // Down through the top edge.
                    (lerp(door, sunk, ease(elapsed / PEEK_DUCK)), Clip { bottom: rect.top, ..Clip::ALL }, stand)
                } else if elapsed < there {
                    (lerp(sunk, hide, (elapsed - sink_end) / travel), Clip::NONE, stand)
                } else if elapsed < back {
                    let phase = ((elapsed - there) % PEEK_CYCLE) / PEEK_CYCLE;
                    let out = if phase < 0.18 {
                        ease(phase / 0.18)
                    } else if phase < 0.62 {
                        1.
                    } else if phase < 0.78 {
                        1. - ease((phase - 0.62) / 0.16)
                    } else {
                        0.
                    };
                    let pose = match spot {
                        Spot::Side { left, .. } if self.pet_has_peek() => {
                            let mut pose = self.pet_pose("peek", left, PetState::Idle);
                            pose.moving = true;
                            pose
                        }
                        Spot::Bottom { .. } => {
                            let mut pose = self.pet_pose("hang", false, PetState::Idle);
                            pose.moving = true;
                            pose
                        }
                        _ => stand,
                    };
                    let share = peek_share(((elapsed - there) / PEEK_CYCLE) as u32, entry);
                    // Her peek drawing is placed by her outline: that share of
                    // her width out past the edge, her head first.
                    let drawn = match spot {
                        Spot::Side { left, .. } => self.pet_peek_x(left, if left { rect.left } else { rect.right }, share, metrics),
                        _ => None,
                    };
                    let reach = match drawn {
                        Some(x) => (x, show.1),
                        None if fixed => show,
                        None => lerp(hide, show, share),
                    };
                    (lerp(hide, reach, out), clip, pose)
                } else if elapsed < rise {
                    (lerp(hide, sunk, (elapsed - back) / travel), Clip::NONE, stand)
                } else {
                    // Up through the top edge, back where she went in.
                    (lerp(sunk, door, ease((elapsed - rise) / PEEK_DUCK)), Clip { bottom: rect.top, ..Clip::ALL }, stand)
                };
                self.pet.world.clip = Some(clip);
                self.pet_place_feet(at.0, at.1, metrics, cx);
                return Some(pose);
            }
            Mode::Pushing { target, until, dir, pull, carried } => {
                let step = if pull { -dir } else { dir } * PUSH_SPEED * metrics.scale * dt;
                let total = carried + step;
                let whole = total.trunc();
                let contact = pet_windows::window(target).and_then(|rect| {
                    let bounds = self.pet_world_bounds();
                    let home = pull && rect.left >= bounds.left && rect.right <= bounds.right;
                    let x = self.pet_push_stand(rect, dir, pull, metrics);
                    (!home && now < until && (self.pet.world.body.x - x).abs() <= 2. * metrics.scale
                        && self.pet_push_edge_visible(target, rect, dir, self.pet.world.body.y, whole, metrics)).then_some(x)
                });
                let Some(x) = contact else {
                    self.pet_finish_push(now);
                    return None;
                };
                if whole != 0. && !pet_windows::nudge_window(target, whole, 0.) {
                    self.pet_finish_push(now);
                    return None;
                }
                self.pet.world.mode = Mode::Pushing { target, until, dir, pull, carried: total - whole };
                let (x, y) = (x + whole, self.pet.world.body.y);
                self.pet_place_feet(x, y, metrics, cx);
                self.pet.world.moving = true;
                // Pulling has its own move once she has learned it.
                let name = if pull && self.pet.move_rows.contains_key("pull") { "pull" } else { "push" };
                let mut pose = match self.pet.move_rows.contains_key(name) {
                    true => self.pet_pose(name, dir < 0., PetState::Run),
                    false => self.pet_run_pose(dir < 0.),
                };
                pose.moving = true;
                pose.pace = 1.4;
                return Some(pose);
            }
            Mode::Ramp { from, to, started, secs, target, dir, pull } => {
                if !pet_windows::window(target).is_some_and(|rect| self.pet_push_edge_visible(target, rect, dir, to.1, 0., metrics)) {
                    self.pet_world_fall(None);
                    return None;
                }
                let t = (now.duration_since(started).as_secs_f32() / secs).min(1.);
                let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                self.pet_place_feet(x, y, metrics, cx);
                self.pet.world.moving = true;
                if t >= 1. {
                    self.pet_world_arrive(Next::Push { target, dir, pull }, metrics, now);
                    return None;
                }
                return Some(self.pet_run_pose(to.0 < from.0));
            }
            Mode::Grounded => {}
        }
        let (pose, seated) = self.pet_world_grounded(state, metrics, dt, now, cx);
        self.pet_world_seat(seated, metrics, dt, cx);
        pose
    }

    /// On the ground: ride the window, play, walk or rest. Also says whether
    /// she is sitting on a window edge.
    fn pet_world_grounded(&mut self, state: PetState, metrics: Metrics, dt: f32, now: Instant, cx: &mut Context<Self>) -> (Option<Pose>, bool) {
        // Grounded: ride along with the window underfoot.
        if !self.pet_world_follow_ground(metrics, cx) {
            self.pet.world.performance = None;
            return (None, false);
        }
        if self.pet.world.dizzy_until.is_some_and(|until| now < until) {
            return (Some(self.pet_pose("dizzy", false, PetState::Failed)), false);
        }
        if let Some(performance) = self.pet.world.performance.take() {
            return (self.pet_performance_tick(performance, Some(metrics), dt, now, cx), false);
        }
        let showing = self.pet.world.showing_until.is_some_and(|until| now < until);
        match self.pet.world.walk {
            Some(walk) if showing => return (self.pet_world_walk(walk, metrics, dt, now, cx), false),
            None => self.pet.world.showing_until = None,
            _ => {}
        }
        if self.pet.care.emote.is_some() || state != PetState::Idle {
            // A move the owner asked for (or the brain chose), or work, plays first.
            self.pet.world.walk = None;
            return (None, false);
        }
        if let Some(pose) = self.pet_activity_pose(now) {
            self.pet.world.walk = None;
            return (Some(pose), false);
        }
        if self.pet.care.asleep {
            self.pet.world.walk = None;
            return (None, false);
        }
        if self.pet_ui_busy() {
            self.pet.world.walk = None;
        } else if let Some(walk) = self.pet.world.walk {
            return (self.pet_world_walk(walk, metrics, dt, now, cx), false);
        } else if self.pet.world.rest_until.is_none_or(|until| now >= until) {
            self.pet_world_choose(metrics, now, None);
            if self.pet.world.walk.is_none() && self.pet.world.mode == Mode::Grounded {
                self.pet_rest_a_while(now);
            }
        }
        // Resting on a window: sit on its top edge, legs over the front.
        let on_window = matches!(self.pet.world.ground, Some(Ground::Window(_)));
        if !on_window || self.pet.world.walk.is_some() || self.pet.world.mode != Mode::Grounded {
            return (None, false);
        }
        if !self.pet.move_rows.contains_key("sit") {
            self.pet_want_pose("sit");
            return (None, false);
        }
        if self.pet.art.as_ref().is_some_and(|art| !art.guides.get("sit").is_some_and(|guide| guide.seat.is_some())) {
            self.pet_want_reseat("sit");
        }
        (Some(self.pet_pose("sit", false, PetState::Idle)), true)
    }

    /// Where her feet go so a wall move's guide line (palms when pushing,
    /// the corner when peeking) lands on `wall`. `left`: the mirrored move.
    fn pet_edge_x(&self, name: &str, left: bool, wall: f32, metrics: Metrics) -> Option<f32> {
        let guide = self.pet.art.as_ref()?.guides.get(name)?;
        let edge = guide.edge?;
        let edge = if left { 1. - edge } else { edge };
        Some(wall + metrics.w / 2. - edge * metrics.w)
    }

    /// Whether she has a peek drawing to peek with.
    fn pet_has_peek(&self) -> bool {
        self.pet.art.as_ref().and_then(|art| art.guides.get("peek")).is_some_and(|guide| guide.span.is_some())
    }

    /// Where she stands to peek out past `wall` in her peek drawing: the
    /// side she leans out on (her head and hand) shows, `share` of her
    /// width, and the rest is behind the window. Taken from her outline, so
    /// it fits any drawing. `left`: out of a left edge (the mirrored move).
    fn pet_peek_x(&self, left: bool, wall: f32, share: f32, metrics: Metrics) -> Option<f32> {
        let (from, to) = self.pet.art.as_ref()?.guides.get("peek")?.span?;
        let edge = to - share * (to - from);
        let edge = if left { 1. - edge } else { edge };
        Some(wall + metrics.w / 2. - edge * metrics.w)
    }

    /// How far above her feet a horizontal guide line (seat, hand grip) was
    /// drawn, in screen pixels.
    fn pet_seat_above_feet(&self, name: &str, metrics: Metrics) -> Option<f32> {
        let seat = self.pet.art.as_ref()?.guides.get(name)?.seat?;
        Some(seat * metrics.h - metrics.gap)
    }

    /// A move drawn without its guide line gets redrawn once with it.
    fn pet_want_guide(&mut self, name: &str) {
        if !self.pet.move_rows.contains_key(name) {
            return;
        }
        let fine = |guide: &crate::pet_moves::Guides| match name {
            "sit" | "hang" => guide.seat.is_some(),
            _ => guide.edge.is_some(),
        };
        if self.pet.art.as_ref().is_some_and(|art| !art.guides.get(name).is_some_and(fine)) {
            self.pet_want_reseat(name);
        }
    }

    /// Ease her down onto (or up off) the window edge she sits on.
    fn pet_world_seat(&mut self, seated: bool, metrics: Metrics, dt: f32, cx: &mut Context<Self>) {
        let target = if seated && self.pet.world.mode == Mode::Grounded {
            // The guide line she was drawn sitting on lands a pixel above the
            // window's top edge; without one, a share of her height.
            match self.pet.art.as_ref().and_then(|art| art.guides.get("sit")).and_then(|guide| guide.seat) {
                Some(seat) => seat * metrics.h - metrics.gap - metrics.scale,
                None => SIT_SINK * (metrics.h - metrics.gap),
            }
        } else {
            0.
        };
        let sink = self.pet.world.sink;
        if sink == target {
            return;
        }
        self.pet.world.sink = if (target - sink).abs() < 0.5 { target } else { sink + (target - sink) * (dt * 9.).min(1.) };
        self.pet.world.moving = true;
        let (x, y) = (self.pet.world.body.x, self.pet.world.body.y);
        self.pet_place_feet(x, y, metrics, cx);
    }

    fn pet_rest_a_while(&mut self, now: Instant) {
        let rest = pet_roam::rest_ms(&mut self.pet.world.rng);
        self.pet.world.rest_until = Some(now + Duration::from_millis(rest));
    }

    fn pet_land(&mut self, ledge: Ledge, metrics: Metrics, cx: &mut Context<Self>) {
        let world = &mut self.pet.world;
        world.mode = Mode::Grounded;
        world.ground = Some(ledge.ground);
        world.anchor = match ledge.ground {
            Ground::Window(id) => world.wins.iter().find(|win| win.id == id).map(|win| win.rect),
            Ground::Floor(_) => None,
        };
        world.body.vx = 0.;
        world.body.vy = 0.;
        let thrown = std::mem::take(&mut world.thrown);
        // Landed where a game wanted her: it carries on from here.
        if let Some((id, next)) = world.on_land.take()
            && ledge.ground == Ground::Window(id)
        {
            world.walk = Some(Walk { to: world.body.x, then: next, carry: false });
            world.rest_until = None;
        }
        let dizzy = std::mem::take(&mut world.dizzy_pending);
        let now = Instant::now();
        world.rest_until = Some(now + Duration::from_millis(1200));
        if dizzy {
            world.dizzy_until = Some(now + DIZZY);
            self.pet_want_pose("dizzy");
            self.pet_want_pose("fall");
            let line = if is_english() { "My head's spinning~" } else { "头好晕～" };
            self.pet_say(line.to_owned(), None, BubbleKind::Info);
            if thrown {
                self.pet_brain_note(tr("主人把你拎起来扔了出去").to_owned(), false);
                self.pet_habit(crate::pet_rules::On::Thrown);
            }
        } else if thrown {
            self.pet_beat(Beat::Celebrate);
        }
        // A game asked for mid-air starts now that she stands.
        if let Some(kind) = self.pet.world.queued_play.take() {
            self.pet.world.dizzy_until = None;
            match kind {
                AfterLanding::Desktop(play) => self.pet_preview_play(play, cx),
                AfterLanding::Action { name, look, member } if look == self.pet_look() => {
                    self.pet_stop_routine();
                    if let Some(id)=member { self.with_member(&id, |this|this.pet_request_manual_action(&name)); } else { self.pet_request_manual_action(&name); }
                }
                AfterLanding::Action { .. } => {}
            }
        }
        let _ = metrics;
    }

    /// Keep standing on what's underfoot. Returns false when the pet fell.
    fn pet_world_follow_ground(&mut self, metrics: Metrics, cx: &mut Context<Self>) -> bool {
        let Some(ground) = self.pet.world.ground else {
            self.pet.world.mode = Mode::Settle;
            return false;
        };
        let (x, y) = (self.pet.world.body.x, self.pet.world.body.y);
        match ground {
            Ground::Window(id) => {
                let Some(rect) = pet_windows::window(id) else {
                    // The window closed or was minimised from under her.
                    let line = if is_english() { "Whoa!" } else { "啊！" };
                    self.pet_world_fall(Some(line));
                    self.pet_brain_note(tr("你站着的窗口不见了，你掉了下来").to_owned(), false);
                    return false;
                };
                let anchor = self.pet.world.anchor.replace(rect).unwrap_or(rect);
                let (dx, dy) = (rect.left - anchor.left, rect.top - anchor.top);
                let (nx, ny) = (x + dx, rect.top);
                if dx != 0. || dy != 0. || (ny - y).abs() > 0.5 {
                    self.pet.world.moving = true;
                    self.pet_place_feet(nx, ny, metrics, cx);
                    if let Some(walk) = self.pet.world.walk.as_mut() {
                        walk.to += dx;
                    }
                }
                // Covered by another window, or walked off the end.
                let still = self
                    .pet
                    .world
                    .ledges
                    .iter()
                    .any(|ledge| ledge.ground == ground && nx >= ledge.left - 2. && nx < ledge.right + 2. && (ledge.y - ny).abs() < 6. * metrics.scale);
                let fresh = self.pet.world.scanned.is_some_and(|at| at.elapsed() < SCAN_EVERY * 2);
                if !still && fresh && dx == 0. && dy == 0. {
                    self.pet_world_fall(None);
                    return false;
                }
            }
            Ground::Floor(_) => {
                let floor = self
                    .pet
                    .world
                    .ledges
                    .iter()
                    .filter(|ledge| matches!(ledge.ground, Ground::Floor(_)) && x >= ledge.left && x < ledge.right)
                    .map(|ledge| ledge.y)
                    .next();
                match floor {
                    Some(floor) if (floor - y).abs() > 0.5 => {
                        if floor > y {
                            // The taskbar moved away: drop to it.
                            self.pet_world_fall(None);
                            return false;
                        }
                        self.pet_place_feet(x, floor, metrics, cx);
                    }
                    None => {
                        self.pet_world_fall(None);
                        return false;
                    }
                    _ => {}
                }
            }
        }
        true
    }

    /// The span of ground the pet can walk on right now.
    fn pet_walkable(&self, metrics: Metrics) -> Option<(f32, f32, f32)> {
        let ground = self.pet.world.ground?;
        let x = self.pet.world.body.x;
        let ledge = self
            .pet
            .world
            .ledges
            .iter()
            .filter(|ledge| ledge.ground == ground && x >= ledge.left - 4. && x <= ledge.right + 4.)
            .min_by(|a, b| (a.y - self.pet.world.body.y).abs().total_cmp(&(b.y - self.pet.world.body.y).abs()))?;
        Some((ledge.left + metrics.half, ledge.right - metrics.half, ledge.y))
    }

    fn pet_world_walk(&mut self, walk: Walk, metrics: Metrics, dt: f32, now: Instant, cx: &mut Context<Self>) -> Option<Pose> {
        let (x, y) = (self.pet.world.body.x, self.pet.world.body.y);
        let contact = match walk.then {
            Next::Push { target, dir, .. } => Some((target, dir, y)),
            Next::RampPush { target, dir, y, .. } => Some((target, dir, y)),
            _ => None,
        };
        if let Some((target, dir, feet)) = contact
            && !pet_windows::window(target).is_some_and(|rect| self.pet_push_edge_visible(target, rect, dir, feet, 0., metrics))
        {
            self.pet.world.walk = None;
            self.pet_rest_a_while(now);
            return None;
        }
        let speed = pet_roam::WALK_SPEED * metrics.scale * if walk.carry { 1.6 } else { 1. };
        let to = match self.pet_walkable(metrics) {
            Some((left, right, _)) => walk.to.clamp(left, right.max(left)),
            None => walk.to,
        };
        let left = to < x;
        self.pet.world.facing_left = left;
        if walk.carry {
            let grip = if left { -(metrics.half + 6.) } else { metrics.half + 6. };
            pet_windows::set_cursor(x + grip, y - metrics.h * 0.45);
            self.pet.world.cursor_still = Some(now);
        }
        if self.pet_advance(to, speed * dt, metrics, cx) {
            self.pet.world.walk = None;
            self.pet_world_arrive(walk.then, metrics, now);
            return None;
        }
        Some(self.pet_run_pose(left))
    }

    /// Reached the end of a walk: do what the walk was for.
    fn pet_world_arrive(&mut self, then: Next, metrics: Metrics, now: Instant) {
        if !matches!(then, Next::Rest) {
            // Playing around now and then turns something up.
            self.pet_maybe_find(0.05);
        }
        let world = &mut self.pet.world;
        match then {
            Next::Rest => {
                self.pet_rest_a_while(now);
            }
            Next::Hop(tx, ty) => {
                let (vx, vy, _) = pet_world::hop((world.body.x, world.body.y), (tx, ty), pet_world::GRAVITY * metrics.scale, 50. * metrics.scale);
                world.body.vx = vx;
                world.body.vy = vy;
                world.mode = Mode::Falling;
                world.ground = None;
            }
            Next::HopInto { x, y, target } => {
                let (vx, vy, _) = pet_world::hop((world.body.x, world.body.y), (x, y), pet_world::GRAVITY * metrics.scale, 50. * metrics.scale);
                world.body.vx = vx;
                world.body.vy = vy;
                world.mode = Mode::Falling;
                world.ground = None;
                world.on_land = Some((target, Next::Lurk { target }));
            }
            Next::Lurk { target } => {
                let Some(rect) = pet_windows::window(target) else {
                    self.pet_rest_a_while(now);
                    return;
                };
                let bounds = self.pet_world_bounds();
                let body = metrics.h - metrics.gap;
                let half = metrics.half;
                // Hanging out of the bottom needs her hang drawing (hands on a line).
                let can_hang = self.pet.move_rows.contains_key("hang") && self.pet_seat_above_feet("hang", metrics).is_some();
                let world = &mut self.pet.world;
                let mut roll = || world.rng.next() as f32;
                let along = |roll: f32| half + (rect.width() - half * 2.).max(0.) * roll;
                let mut spots = vec![Spot::Top { along: along(roll()) }];
                if rect.height() >= body * 1.05 {
                    let drop = body * 1.05 + (rect.height() - body * 1.05) * roll();
                    if rect.left - half * 1.2 >= bounds.left {
                        spots.push(Spot::Side { left: true, drop });
                    }
                    if rect.right + half * 1.2 <= bounds.right {
                        spots.push(Spot::Side { left: false, drop });
                    }
                }
                if can_hang && rect.bottom + body * 1.1 <= bounds.bottom {
                    spots.push(Spot::Bottom { along: along(roll()) });
                }
                let spot = spots[(roll() * spots.len() as f32) as usize % spots.len()];
                let cycles = 2 + (roll() * 2.) as u32;
                let entry = (world.body.x - rect.left).clamp(half, (rect.width() - half).max(half));
                world.mode = Mode::Lurking { target, started: now, cycles, entry, spot };
                world.ground = None;
                if matches!(spot, Spot::Side { .. }) {
                    self.pet_want_pose("peek");
                    self.pet_want_reseat("peek");
                }
            }
            Next::Climb { wall, right, top, onto } => {
                self.pet_want_pose("climb");
                let world = &mut self.pet.world;
                world.mode = Mode::Climbing { wall, right, top, onto };
                world.ground = None;
            }
            Next::Peek { target, left_edge } => {
                self.pet_want_pose("peek");
                if self.pet.move_rows.contains_key("peek") {
                    self.pet_want_reseat("peek");
                }
                let world = &mut self.pet.world;
                let cycles = 2 + (world.rng.next() * 2.) as u32;
                let edge = if left_edge {
                    pet_windows::window(target).map_or(world.body.x, |rect| rect.left)
                } else {
                    pet_windows::window(target).map_or(world.body.x, |rect| rect.right)
                };
                // Somewhere along the edge, all of her hidden behind the window.
                let ground = world.body.y;
                let body = metrics.h - metrics.gap;
                let drop = pet_windows::window(target).map_or(0., |rect| {
                    let (low, high) = (rect.top + body * 1.05, rect.bottom.min(ground));
                    let feet = if high > low { low + (high - low) * world.rng.next() as f32 } else { ground };
                    feet - rect.top
                });
                world.mode = Mode::Peeking { target, started: now, cycles, edge, left_edge, below: false, ground, drop };
            }
            Next::PeekBelow => {
                let Some(taskbar) = pet_windows::taskbar() else {
                    self.pet_rest_a_while(now);
                    return;
                };
                let world = &mut self.pet.world;
                let cycles = 2 + (world.rng.next() * 2.) as u32;
                let edge = world.body.x;
                let ground = world.body.y;
                world.mode = Mode::Peeking { target: taskbar, started: now, cycles, edge, left_edge: false, below: true, ground, drop: 0. };
            }
            Next::Push { target, dir, pull } => {
                let Some(rect) = pet_windows::window(target)
                    .filter(|rect| self.pet_push_edge_visible(target, *rect, dir, self.pet.world.body.y, 0., metrics))
                else {
                    self.pet_finish_push(now);
                    return;
                };
                let stand = self.pet_push_stand(rect, dir, pull, metrics);
                if (self.pet.world.body.x - stand).abs() > 2. * metrics.scale {
                    self.pet_finish_push(now);
                    return;
                }
                self.pet_want_pose("push");
                if pull {
                    self.pet_want_pose("pull");
                }
                let name = if pull && self.pet.move_rows.contains_key("pull") { "pull" } else { "push" };
                if self.pet.move_rows.contains_key(name) {
                    self.pet_want_guide(name);
                }
                // Hands on the window's edge, where the guide line was drawn.
                self.pet.world.body.x = stand;
                let world = &mut self.pet.world;
                let until = now + Duration::from_millis(if pull { 4000 } else { 1300 });
                world.mode = Mode::Pushing { target, until, dir, pull, carried: 0. };
            }
            Next::RampPush { target, dir, pull, x, y } => {
                let world = &mut self.pet.world;
                let from = (world.body.x, world.body.y);
                let distance = ((x - from.0).powi(2) + (y - from.1).powi(2)).sqrt();
                let secs = distance / (pet_roam::WALK_SPEED * metrics.scale * 1.3);
                world.ground = None;
                world.mode = Mode::Ramp { from, to: (x, y), started: now, secs: secs.max(0.2), target, dir, pull };
            }
            Next::Greet => {
                self.pet_play_emote("wave");
                self.pet_rest_a_while(now);
            }
            Next::Prank => {
                // Grab the cursor and stroll off with it for a moment.
                let away = if world.rng.next() < 0.5 { -1. } else { 1. };
                let to = world.body.x + away * 220. * metrics.scale;
                world.walk = Some(Walk { to, then: Next::Rest, carry: true });
            }
        }
    }

    /// Out from behind: all of her shows again.
    fn pet_unclip(&mut self) {
        self.pet.world.clip = None;
    }

    /// Pick the next thing to do while idle on the ground. With `force`,
    /// only that game is considered and its usual limits (settings, distance,
    /// a resting cursor) are relaxed: the owner asked to see it. Returns
    /// whether something was started.
    fn pet_world_choose(&mut self, metrics: Metrics, now: Instant, force: Option<Play>) -> bool {
        let Some((left, right, floor_y)) = self.pet_walkable(metrics) else { return false };
        let play = self.settings.display.pet.play.clone();
        let roam = self.settings.display.pet.roam;
        let want = |kind: Play, enabled: bool| force.map_or(enabled, |forced| forced == kind);
        let reach = |limit: f32| if force.is_some() { f32::INFINITY } else { limit * metrics.scale };
        let (r1, r2) = (self.pet.world.rng.next(), self.pet.world.rng.next());
        let world = &self.pet.world;
        let (x, y) = (world.body.x, world.body.y);
        let s = metrics.scale;
        let mut options: Vec<(f32, Next, f32)> = Vec::new();
        // Say hi to a resting cursor nearby on the same level.
        let chase = want(Play::Chase, play.chase) || want(Play::Prank, false);
        if chase && let Some((cx_, cy)) = world.cursor {
            let resting = world.cursor_still.map_or(Duration::ZERO, |still| now.duration_since(still));
            let level = cy >= floor_y - metrics.h * 1.4 && cy <= floor_y + 10. * s && cx_ >= left && cx_ <= right;
            if force.is_some() || (resting >= CURSOR_REST && level && (cx_ - x).abs() > metrics.w * 0.8) {
                let side = if cx_ > x { -1. } else { 1. };
                let to = (cx_ + side * (metrics.half + 14. * s)).clamp(left, right.max(left));
                let prank = force == Some(Play::Prank)
                    || (force.is_none() && play.prank && resting >= Duration::from_secs(6) && r1 < 0.45);
                options.push((to, if prank { Next::Prank } else { Next::Greet }, 14.));
            }
        }
        if roam && force.is_none() {
            options.push((f32::NAN, Next::Rest, 38.));
        }
        // Hop onto a nearby ledge.
        if want(Play::Windows, roam && play.windows) {
            let current = world.ground;
            let hops: Vec<(f32, f32)> = world
                .ledges
                .iter()
                .filter(|ledge| Some(ledge.ground) != current && ledge.right - ledge.left >= metrics.half * 2.6)
                .filter(|ledge| force.is_none() || matches!(ledge.ground, Ground::Window(_)) || current.is_some_and(|ground| matches!(ground, Ground::Window(_))))
                .filter_map(|ledge| {
                    let tx = x.clamp(ledge.left + metrics.half, ledge.right - metrics.half);
                    let rise = y - ledge.y;
                    ((tx - x).abs() <= reach(650.) && (force.is_some() || rise <= 420. * s.max(1.)) && rise.abs() > 30. * s)
                        .then_some((tx, ledge.y))
                })
                .collect();
            if !hops.is_empty() {
                let (tx, ty) = hops[(r2 * hops.len() as f64) as usize % hops.len()];
                options.push((x, Next::Hop(tx, ty), 20.));
            }
        }
        // Climb the side of a window that reaches down to this level, or the
        // edge of the screen.
        if want(Play::Climb, roam && play.climb) {
            for win in &world.wins {
                let reaches = win.rect.bottom >= y - 24. * s && win.rect.top < y - metrics.h * 1.3;
                if !reaches {
                    continue;
                }
                let onto = world
                    .ledges
                    .iter()
                    .any(|ledge| ledge.ground == Ground::Window(win.id))
                    .then_some(win.id);
                for (wall, on_right) in [(win.rect.left, true), (win.rect.right, false)] {
                    let stand = if on_right { wall - metrics.half } else { wall + metrics.half };
                    if stand >= left && stand <= right && (stand - x).abs() < reach(700.) {
                        options.push((stand, Next::Climb { wall, right: on_right, top: win.rect.top, onto }, 6.));
                    }
                }
            }
            if matches!(world.ground, Some(Ground::Floor(_)))
                && let Some((work, _)) = world.screens.iter().find(|(work, _)| work.contains(x, y - 1.))
            {
                for (wall, on_right) in [(work.left, false), (work.right, true)] {
                    let stand = if on_right { wall - metrics.half } else { wall + metrics.half };
                    if (stand - x).abs() < reach(600.) {
                        options.push((stand, Next::Climb { wall, right: on_right, top: f32::NEG_INFINITY, onto: None }, 4.));
                    }
                }
            }
        }
        // Peek out of a window: hop onto its top somewhere, sink into it and
        // pop out of one of its edges. Only the topmost window, so no other
        // window covers the edge she peeks from. With no window top to stand
        // on, peek out from behind the window in front at her own level.
        let peek = want(Play::Peek, roam && play.peek);
        let body = metrics.h - metrics.gap;
        let lurk: Option<(f32, Next, f32)> = if peek {
            world
                .wins
                .iter()
                .find(|win| {
                    let full_screen = world.screens.iter().any(|(_, monitor)| {
                        win.rect.left <= monitor.left && win.rect.top <= monitor.top && win.rect.right >= monitor.right && win.rect.bottom >= monitor.bottom
                    });
                    !full_screen
                })
                .filter(|win| win.rect.height() >= body * 1.2 && win.rect.width() >= metrics.half * 3.)
                .and_then(|win| {
                    let ledge = world.ledges.iter().find(|ledge| ledge.ground == Ground::Window(win.id))?;
                    let tx = ledge.left + metrics.half + (ledge.right - ledge.left - metrics.half * 2.).max(0.) * r2 as f32;
                    if world.ground == Some(ledge.ground) {
                        return Some((tx, Next::Lurk { target: win.id }, 9.));
                    }
                    let rise = y - ledge.y;
                    let near = force.is_some() || ((tx - x).abs() <= reach(650.) && rise <= 420. * s.max(1.) && rise > 30. * s);
                    near.then_some((x, Next::HopInto { x: tx, y: ledge.y, target: win.id }, 9.))
                })
        } else {
            None
        };
        let has_lurk = lurk.is_some();
        options.extend(lurk);
        if peek
            && !has_lurk
            // The topmost window that covers her middle (so all of her can
            // hide behind it) with an edge she can walk to.
            && let Some(front) = world.wins.iter().find(|win| {
                let middle = y - metrics.h * 0.5;
                win.rect.bottom >= middle
                    && win.rect.top <= middle
                    && [win.rect.left, win.rect.right].iter().any(|edge| *edge >= left && *edge <= right)
            })
        {
            for (edge, left_edge) in [(front.rect.left, true), (front.rect.right, false)] {
                // She walks up beside the edge, then slips in behind.
                let stand = if left_edge { edge - metrics.half - 2. } else { edge + metrics.half + 2. };
                if stand >= left && stand <= right && (stand - x).abs() < reach(700.) {
                    options.push((stand, Next::Peek { target: front.id, left_edge }, 7.));
                }
            }
        }
        // Push a window from the side: one beside her at her height, or one
        // hanging higher up that she walks up an invisible slope to reach.
        if want(Play::Push, roam && play.push) {
            let body = metrics.h - metrics.gap;
            let bounds = self.pet_world_bounds();
            for win in world.wins.iter().take(8) {
                // Any window that can move: maximised ones fill their screen.
                if win.maximized {
                    continue;
                }
                // Feet where her upper half meets the window's side: up a
                // slope to a window above her, down one to a window below.
                let feet = y.clamp((win.rect.top + body * 0.6).min(win.rect.bottom), win.rect.bottom + body * 0.45);
                let rise = (y - feet).abs();
                if force.is_none() && rise > 520. * s {
                    continue;
                }
                for dir in [1., -1.] {
                    // Its far side already off screen: pushing would lose it,
                    // so she pulls it back instead (and likes doing that more).
                    let far = if dir > 0. { win.rect.right > bounds.right } else { win.rect.left < bounds.left };
                    let weight = if far { 9. } else { 4. };
                    let stand = self.pet_push_stand(win.rect, dir, far, metrics);
                    if stand - metrics.half < bounds.left || stand + metrics.half > bounds.right || (stand - x).abs() > reach(900.) {
                        continue;
                    }
                    let at_ground = rise < 12. * s;
                    if !self.pet_push_edge_visible(win.id, win.rect, dir, if at_ground { y } else { feet }, 0., metrics) {
                        continue;
                    }
                    if at_ground {
                        if stand >= left && stand <= right {
                            options.push((stand, Next::Push { target: win.id, dir, pull: far }, weight));
                        }
                    } else {
                        // Start the slope back from the window, on her ground.
                        let start = (stand - dir * rise * 0.9).clamp(left, right.max(left));
                        options.push((start, Next::RampPush { target: win.id, dir, pull: far, x: stand, y: feet }, weight));
                    }
                }
            }
        }
        // Or sink behind the taskbar and peek over its edge.
        if want(Play::Taskbar, roam && play.taskbar) && matches!(world.ground, Some(Ground::Floor(_))) {
            options.push((x, Next::PeekBelow, 4.));
        }
        let total: f32 = options.iter().map(|(_, _, weight)| weight).sum();
        if total <= 0. {
            return false;
        }
        let mut pick = self.pet.world.rng.next() as f32 * total;
        let mut chosen = None;
        for (to, next, weight) in options {
            if pick < weight {
                chosen = Some((to, next));
                break;
            }
            pick -= weight;
        }
        let Some((to, next)) = chosen else { return false };
        let world = &mut self.pet.world;
        world.rest_until = None;
        match next {
            Next::Rest => match pet_roam::next_stroll(&mut world.rng, left, right, x) {
                Some(to) => world.walk = Some(Walk { to, then: Next::Rest, carry: false }),
                None => self.pet_rest_a_while(now),
            },
            next => world.walk = Some(Walk { to, then: next, carry: false }),
        }
        true
    }

    /// Settings → desktop play → "try it": perform one game now.
    /// A habit asks for a game: only one the owner allows, and only while
    /// she stands free on the desktop (never cutting a game short).
    pub(super) fn pet_world_try(&mut self, kind: Play) -> bool {
        let play = &self.settings.display.pet.play;
        let allowed = match kind {
            Play::Windows => play.windows,
            Play::Climb => play.climb,
            Play::Peek => play.peek,
            Play::Taskbar => play.taskbar,
            Play::Push => play.push,
            Play::Chase => play.chase,
            _ => false,
        };
        if !allowed || !self.pet_world_active() || self.pet.world.mode != Mode::Grounded || self.pet.world.walk.is_some() {
            return false;
        }
        let Some(metrics) = self.pet_world_metrics() else { return false };
        let now = Instant::now();
        let chosen = self.pet_world_choose(metrics, now, Some(kind));
        if chosen {
            self.pet.world.showing_until = Some(now + Duration::from_secs(30));
        }
        chosen
    }

    pub(super) fn pet_preview_play(&mut self, kind: Play, cx: &mut Context<Self>) {
        self.pet.world.performance = None;
        let now = Instant::now();
        let say = |this: &mut Self, zh: &str, en: &str| {
            this.pet_say(if is_english() { en } else { zh }.to_owned(), None, BubbleKind::Info);
        };
        match kind {
            Play::Typing | Play::Music => {
                let dance = kind == Play::Music;
                self.pet.care.emote = None;
                self.pet.fun.preview_until = Some(now + Duration::from_secs(5));
                self.pet.fun.preview_dance = dance;
                let pose = if dance { "dance" } else { "typing" };
                if self.pet.move_rows.contains_key(pose) {
                    say(self, if dance { "♪～" } else { "噼里啪啦～" }, if dance { "♪~" } else { "Tap tap tap~" });
                } else {
                    self.pet_want_pose(pose);
                    let (zh, en) = if dance {
                        ("我还没学会跳舞，正在学～先蹦两下给你看", "Still learning to dance~ a little hop for now")
                    } else {
                        ("我还没学会打字，正在学～先给你看我认真的样子", "Still learning to type~ here's my focused face for now")
                    };
                    say(self, zh, en);
                }
            }
            Play::System => self.pet_fun_report_system(),
            Play::Quiet if self.pet_world_active() => {
                self.pet.world.hide_until = Some(now + Duration::from_millis(2500));
                say(self, "全屏时我会这样躲起来～", "This is how I hide during full screen~");
            }
            _ if !self.pet_world_active() => {
                say(self, "把我放到桌面上才能玩这个哦", "Put me on the desktop to play this");
            }
            _ if !self.pet_world_interrupt(cx) => {
                // In the air: play it the moment she lands.
                self.pet.world.queued_play = Some(AfterLanding::Desktop(kind));
                say(self, "落地就来～", "Right after I land~");
            }
            _ => {
                let Some(metrics) = self.pet_world_metrics() else { return };
                self.pet.care.emote = None;
                // The game asked for wins over the typing / dance poses.
                self.pet.fun.typing.clear();
                self.pet.fun.preview_until = None;
                self.pet.world.dizzy_until = None;
                if !self.pet_world_choose(metrics, now, Some(kind)) {
                    let (zh, en) = match kind {
                        Play::Windows => (
                            "没找到能站的窗口顶（最大化或贴着屏幕顶的窗口站不上去）",
                            "No window top to stand on (maximised or screen-high windows don't count)",
                        ),
                        Play::Climb => ("这里没有能爬的墙", "No wall to climb here"),
                        Play::Peek => ("身边没有能躲的窗口", "No window beside me to hide behind"),
                        Play::Taskbar => ("我得站在任务栏上才能躲下去", "I need to be on the taskbar to hide behind it"),
                        Play::Push => ("附近没有露出可推边缘的窗口", "No movable window with an exposed edge nearby"),
                        _ => ("现在做不了", "Can't right now"),
                    };
                    say(self, zh, en);
                } else {
                    self.pet.world.showing_until = Some(now + Duration::from_secs(30));
                    let (zh, en) = match kind {
                        Play::Windows => ("跳上去咯～", "Up I go~"),
                        Play::Climb => ("看我爬墙～", "Watch me climb~"),
                        Play::Peek => ("我躲起来偷看你～", "Hiding to peek at you~"),
                        Play::Taskbar => ("我躲到任务栏后面啦～", "Ducking behind the taskbar~"),
                        Play::Push => ("看我把它推开～", "Watch me push it~"),
                        Play::Chase => ("找鼠标去～", "Off to find the cursor~"),
                        Play::Prank => ("嘿嘿，借你鼠标玩玩～", "Hehe, borrowing your cursor~"),
                        _ => ("来啦～", "Here I go~"),
                    };
                    say(self, zh, en);
                }
            }
        }
        self.pet_repaint(cx);
    }

    /// Track the cursor: resting, near or far, and wave when it comes back.
    fn pet_world_cursor(&mut self, metrics: Metrics, now: Instant) {
        let Some(cursor) = pet_windows::cursor() else { return };
        let world = &mut self.pet.world;
        let moved = world.cursor.is_none_or(|(x, y)| (x - cursor.0).abs() + (y - cursor.1).abs() > 3.);
        if moved {
            world.cursor_rest_fired = false;
            world.cursor = Some(cursor);
            world.cursor_still = Some(now);
        }
        if !world.cursor_rest_fired && world.mode == Mode::Grounded && world.walk.is_none() && world.performance.is_none()
            && world.cursor_still.is_some_and(|at| now.duration_since(at) >= CURSOR_REST)
        {
            world.cursor_rest_fired = true;
            self.pet_habit(crate::pet_rules::On::CursorRest);
        }
        let world = &mut self.pet.world;
        let center = (world.body.x, world.body.y - metrics.h * 0.4);
        let near = ((cursor.0 - center.0).powi(2) + (cursor.1 - center.1).powi(2)).sqrt() < 220. * metrics.scale;
        if near && !world.cursor_near {
            let greet = world.cursor_away.is_some_and(|away| now.duration_since(away) >= GREET_AFTER);
            world.cursor_near = true;
            world.cursor_away = None;
            if greet && self.settings.display.pet.play.chase && world.mode == Mode::Grounded && world.walk.is_none() {
                self.pet_play_emote("wave");
            }
        } else if !near && world.cursor_near {
            world.cursor_near = false;
            world.cursor_away = Some(now);
        } else if !near && world.cursor_away.is_none() {
            world.cursor_away = Some(now);
        }
    }

    /// Hide while something runs full screen on the pet's monitor.
    fn pet_world_quiet(&mut self, metrics: Metrics, cx: &mut Context<Self>) -> bool {
        let previewing = self.pet.world.hide_until.is_some_and(|until| Instant::now() < until);
        let quiet = previewing || self.settings.display.pet.play.quiet
            && crate::pet_senses::focus().is_some_and(|focus| {
                focus.fullscreen && !focus.app.to_lowercase().contains("hermes-desktop-lite")
            })
            && {
                // Only when it covers the pet's own monitor.
                let (x, y) = (self.pet.world.body.x, self.pet.world.body.y - metrics.h * 0.5);
                self.pet.world.wins.first().is_some_and(|front| front.rect.contains(x, y))
            };
        if quiet != self.pet.world.hidden {
            self.pet.world.hidden = quiet;
            if let Some(hwnd) = self.pet.view.overlay.as_ref().and_then(|overlay| overlay.hwnd) {
                super::pet_view::native::set_alpha(hwnd, if quiet { 0 } else { 255 });
            }
            cx.notify();
        }
        quiet
    }

    /// Forget the desktop world (placement changed, overlay closed).
    pub(super) fn pet_world_reset(&mut self) {
        self.pet_unclip();
        self.pet.view.pair_shift = [0.; 2];
        self.pet.world = World::default();
    }
}


impl Desktop {
    /// Off the ground (falling, climbing, hanging, peeking…): moves wait.
    pub(super) fn pet_world_airborne(&self) -> bool {
        self.pet_world_active() && !matches!(self.pet.world.mode, Mode::Grounded | Mode::Settle)
    }

    pub(super) fn pet_defer_until_landing(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        if !self.pet_world_airborne() || self.pet_world_interrupt(cx) { return false; }
        self.pet.world.performance = None;
        self.pet.world.queued_play = Some(AfterLanding::Action { name: name.to_owned(), look: self.pet_look(), member:self.pet_action_needs_companion(name).then(||self.pet.cast.current.clone()) });
        true
    }

    /// Stop a game in progress for one the owner asked for: come out from
    /// behind a window, stop pushing, let go of a wall. Says whether she is
    /// on her feet now (a dropped pet still has to land).
    fn pet_world_interrupt(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(metrics) = self.pet_world_metrics() else { return false };
        match self.pet.world.mode {
            Mode::Lurking { target, entry, .. } => {
                self.pet_unclip();
                match pet_windows::window(target) {
                    Some(rect) => {
                        self.pet_place_feet(rect.left + entry, rect.top, metrics, cx);
                        let world = &mut self.pet.world;
                        world.mode = Mode::Grounded;
                        world.ground = Some(Ground::Window(target));
                        world.anchor = Some(rect);
                        true
                    }
                    None => {
                        self.pet_world_fall(None);
                        false
                    }
                }
            }
            Mode::Peeking { edge, left_edge, below, ground, .. } => {
                self.pet_unclip();
                let (x, y) = (self.pet.world.body.x, self.pet.world.body.y);
                let floor = self.pet_floor_under(x).unwrap_or(y);
                let (x, y) = if below { (x, floor) } else { (edge + if left_edge { -1. } else { 1. } * (metrics.half + 2.), ground) };
                self.pet.world.mode = Mode::Grounded;
                self.pet_place_feet(x, y, metrics, cx);
                true
            }
            Mode::Pushing { .. } => {
                self.pet.world.mode = Mode::Grounded;
                true
            }
            Mode::Climbing { .. } | Mode::Hanging { .. } => {
                self.pet_world_fall(None);
                false
            }
            _ => !self.pet_world_airborne(),
        }
    }
}

impl Desktop {
    /// The floor (taskbar edge) under x, if any.
    fn pet_floor_under(&self, x: f32) -> Option<f32> {
        self.pet
            .world
            .ledges
            .iter()
            .find(|ledge| matches!(ledge.ground, Ground::Floor(_)) && x >= ledge.left && x < ledge.right)
            .map(|ledge| ledge.y)
    }
}
