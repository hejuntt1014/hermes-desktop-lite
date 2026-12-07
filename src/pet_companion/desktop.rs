//! A separate, sprite-sized Windows surface lets the two animals separate without
//! a desktop-sized transparent window. The main pet's clock drives both bodies.
use super::super::pet_view::{native, sprite_cell};
use super::{BuddyFrame, Desktop, PlayTurn};
use crate::pet_world::{self, Body, Ground, Ledge};
use gpui::{
    App, AppContext, Bounds, Context, MouseButton, Render, WeakEntity, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use std::time::Instant;

struct BuddyWindow {
    owner: WeakEntity<Desktop>,
    frame: BuddyFrame,
    row: usize,
    ball: Option<(f32, f32)>,
    inset: f32,
    facing_left: bool,
}

impl Render for BuddyWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let owner = self.owner.clone();
        let f = &self.frame;
        let player = self.owner.clone();
        let member = f.member.clone();
        let batter = member.clone();
        div()
            .size_full()
            .relative()
            .child(
                sprite_cell(&f.art, self.row, f.frame, f.size, f.size)
                    .id("companion")
                    .absolute()
                    .left(px(self.inset))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        let scale = window.scale_factor();
                        let offset = (f32::from(event.position.x) * scale, f32::from(event.position.y) * scale);
                        let _ = owner.update(cx, |this, cx| {
                            this.with_member(&member, |this| {
                                if this.pet.buddy_surface.hug_from.is_some() || this.pet.buddy_surface.performing_path {
                                    this.pet_stop_routine();
                                }
                                this.pet.buddy_surface.grab(offset);
                            });
                            this.pet_repaint(cx);
                        });
                    }),
            )
            .children(
                f.treat_at(self.facing_left)
                    .map(|(x, y)| super::treat(self.inset + x, y, f.size)),
            )
            .children(self.ball.map(|(x, y)| {
                div()
                    .id("companion-ball")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .size(px(BALL))
                    .rounded_full()
                    .bg(gpui::rgb(0xed9aaf))
                    .border_2()
                    .border_color(gpui::rgb(0xd47994))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = player.update(cx, |this, _| {
                            this.with_member(&batter, |this| this.pet.buddy_surface.bat_ball())
                        });
                    })
            }))
    }
}

const BALL: f32 = 12.;

struct Ball {
    x: f32,
    pass: f32,
    height: f32,
    speed: f32,
    until: Instant,
}

struct Floating {
    win: WindowHandle<BuddyWindow>,
    hwnd: isize,
    size: (f32, f32),
    position: [f32; 2],
    through: bool,
}

struct Grab {
    cursor: (i32, i32),
    start: (f32, f32),
    moved: bool,
}

#[derive(Default)]
pub(in super::super) struct BuddySurface {
    window: Option<Floating>,
    opening: bool,
    body: Body,
    ground: Option<Ground>,
    anchor: Option<f32>,
    drag: Option<Grab>,
    carry_side: Option<f32>,
    hug_from: Option<(f32, f32)>,
    performing_path: bool,
    pub moving: bool,
    pub walking: bool,
    pub stride_distance: f32,
    last_stride: Option<Instant>,
    hop_target: Option<Ground>,
    pat_target: Option<(f32, Instant)>,
    pub close_enough: bool,
    last: Option<Instant>,
    facing_left: bool,
    ball: Option<Ball>,
}

impl BuddySurface {
    pub fn feet(&self) -> [f32; 2] {
        [self.body.x, self.body.y]
    }
    pub fn left_of(&self, x: f32) -> bool {
        self.body.x < x
    }
    pub fn ball_pass(&self) -> Option<f32> {
        self.ball.as_ref().map(|ball| ball.pass)
    }
    pub fn stop_play(&mut self) {
        self.ball = None;
    }
    pub fn on_ledge(&self, ground: Option<Ground>) -> Option<f32> {
        (self.drag.is_none() && self.carry_side.is_none() && ground.is_some() && self.ground == ground)
            .then_some(self.body.x)
    }
    pub fn hwnd(&self) -> isize {
        self.window.as_ref().map_or(0, |w| w.hwnd)
    }
    pub fn available(&self) -> bool {
        self.window.is_some() && self.drag.is_none()
    }
    pub fn toss(&mut self, now: Instant, scale: f32) {
        if self.ground.is_none() || self.drag.is_some() {
            return;
        }
        let dir = if self.facing_left { -1. } else { 1. };
        self.ball = Some(Ball {
            x: self.body.x + dir * 18. * scale,
            pass: 0.,
            height: 0.,
            speed: dir * 180. * scale,
            until: now + std::time::Duration::from_millis(5200),
        });
    }
    fn bat_ball(&mut self) {
        if let Some(ball) = &mut self.ball {
            let dir = if ball.x >= self.body.x { 1. } else { -1. };
            ball.speed = dir * 220.;
        }
    }
    pub(super) fn react_to_pat(&mut self, friendly: bool) {
        let Some((x, _)) = native::cursor() else { return };
        let Some(window) = &self.window else { return };
        let width = window.size.1;
        let toward = if x as f32 >= self.body.x { 1. } else { -1. };
        let target = if friendly {
            x as f32
        } else {
            self.body.x - toward * width * 0.22
        };
        self.pat_target = Some((target, Instant::now() + std::time::Duration::from_millis(1100)));
    }

    fn grab(&mut self, offset: (f32, f32)) {
        let Some(window) = &self.window else { return };
        // Use the button-down event. A quick drag may already have reached
        // the destination when the next physics frame polls the pointer.
        let [left, top] = window.position;
        self.drag = Some(Grab {
            cursor: ((left + offset.0).round() as i32, (top + offset.1).round() as i32),
            start: (self.body.x, self.body.y),
            moved: false,
        });
        self.ball = None;
        self.body.vx = 0.;
        self.body.vy = 0.;
        self.moving = true;
    }
}

impl Desktop {
    pub(in super::super) fn pet_close_buddy(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.pet.buddy_surface.window.take() {
            let _ = w.win.update(cx, |_, w, _| w.remove_window());
        }
        self.pet.buddy_surface = BuddySurface::default();
    }
    pub(in super::super) fn pet_recall_buddy(&mut self, cx: &mut Context<Self>) {
        self.pet.household.pane = None;
        if !self.pet_companion_present() {
            self.pet_close_buddy(cx);
        } else if let Some(frame) = self.pet_buddy_frame() {
            let scale = self.pet.view.overlay.as_ref().map_or(1., |o| o.scale);
            self.pet_place_buddy(&frame, scale);
            self.pet_repaint(cx);
        }
    }

    pub(in super::super) fn pet_rendezvous(&mut self, cx: &mut Context<Self>) {
        if !self.pet_world_active() || !self.pet.buddy_surface.available() {
            return;
        }
        let (_, _, parent, ground) = self.pet_buddy_scene();
        let stage = &self.pet.buddy_surface;
        if stage.ground.is_none() || ground.is_none() || stage.ground == ground {
            return;
        }
        if parent.y < stage.body.y && stage.hop_target != ground {
            let scale = self.pet.view.overlay.as_ref().map_or(1., |o| o.scale);
            let Some(frame) = self.pet_buddy_frame() else { return };
            let (target, _) = self.pet_buddy_landing(&frame, scale, stage.body.x < parent.x);
            let stage = &mut self.pet.buddy_surface;
            (stage.body.vx, stage.body.vy, _) = pet_world::hop(
                (stage.body.x, stage.body.y),
                (target.x, target.y),
                pet_world::GRAVITY * scale,
                24. * scale,
            );
            stage.hop_target = ground;
            stage.ground = None;
        } else {
            self.pet_recall_buddy(cx);
        }
    }

    fn pet_buddy_landing(&self, f: &BuddyFrame, scale: f32, prefer_left: bool) -> (Body, Option<Ground>) {
        let (ledges, bounds, parent, _) = self.pet_buddy_scene();
        let ledge = pet_world::ledge_under(ledges, parent.x, parent.y, 6. * scale);
        let (left, right, y) = ledge.map_or((bounds.left, bounds.right, parent.y), |l| (l.left, l.right, l.y));
        let margin = f.size * f.half_width * scale;
        let gap = f.offset * scale;
        let x = f.station(
            parent.x,
            left + margin,
            (right - margin).max(left + margin),
            gap,
            scale,
            prefer_left,
        );
        let body = Body {
            x: x.clamp(left + margin, (right - margin).max(left + margin)),
            y,
            ..Default::default()
        };
        (body, ledge.map(|l| l.ground))
    }

    fn pet_place_buddy(&mut self, f: &BuddyFrame, scale: f32) {
        let (body, ground) = self.pet_buddy_landing(f, scale, false);
        // Keep the native surface when an already-visible animal is called over.
        let previous = std::mem::take(&mut self.pet.buddy_surface);
        self.pet.buddy_surface = BuddySurface {
            body,
            ground,
            window: previous.window,
            opening: previous.opening,
            ..Default::default()
        };
    }

    fn open_buddy(&mut self, f: BuddyFrame, scale: f32, cx: &mut Context<Self>) {
        self.pet_place_buddy(&f, scale);
        let body = self.pet.buddy_surface.body;
        self.pet.buddy_surface.opening = true;
        let weak = cx.weak_entity();
        let side = f.size;
        let position = [
            (body.x - side * scale * 0.5).round(),
            (body.y - side * scale * 0.96).round(),
        ];
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(body.x / scale - side * 0.5), px(body.y / scale - side * 0.96)),
                size(px(side), px(side)),
            ))),
            titlebar: None,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            kind: WindowKind::PopUp,
            window_background: WindowBackgroundAppearance::Transparent,
            inactive_frame_interval: None,
            ..Default::default()
        };
        let member = f.member.clone();
        App::defer(cx, move |cx| {
            let owner = weak.clone();
            let first_row = f.row(false);
            let result = cx.open_window(options, move |window, cx| {
                native::prepare_overlay(window);
                cx.new(|_| BuddyWindow {
                    owner,
                    frame: f,
                    row: first_row,
                    inset: 0.,
                    facing_left: false,
                    ball: None,
                })
            });
            let _ = weak.update(cx, |this, cx| {
                if !this.pet_members().iter().any(|f| f.id == member) {
                    if let Ok(win) = result {
                        let _ = win.update(cx, |_, w, _| w.remove_window());
                    }
                    return;
                }
                this.with_member(&member, |this| {
                    this.pet.buddy_surface.opening = false;
                    if let Ok(win) = result {
                        if !this.family_visible() || !this.pet_world_active() {
                            let _ = win.update(cx, |_, w, _| w.remove_window());
                            return;
                        }
                        let hwnd = win.update(cx, |_, w, _| native::raw(w)).ok().flatten().unwrap_or(0);
                        native::move_to(hwnd, position);
                        this.pet.buddy_surface.window = Some(Floating {
                            win,
                            hwnd,
                            size: (side, side),
                            position,
                            through: false,
                        });
                    }
                });
            });
        });
    }

    pub(in super::super) fn pet_step_buddy(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self.pet_overlay_active() || !self.family_visible() {
            self.pet.household.pane = None;
        }
        if !self.pet_world_active() || !self.family_visible() {
            if self.pet.buddy_surface.window.is_some() {
                self.pet_close_buddy(cx)
            }
            return;
        }
        // Streaming a pose or changing DPI must never reset this actor's body.
        let Some(f) = self.pet_buddy_frame() else { return };
        let scale = self.pet.view.overlay.as_ref().unwrap().scale;
        if self.pet.buddy_surface.window.is_none() {
            if !self.pet.buddy_surface.opening {
                self.open_buddy(f, scale, cx)
            }
            return;
        }
        let (ledges, bounds, parent, parent_ground) = self.pet_buddy_scene();
        let ground = self.pet.buddy_surface.ground;
        let ledge = ledges
            .iter()
            .filter(|l| Some(l.ground) == ground)
            .min_by(|a, b| {
                let dist = |l: &Ledge| {
                    (self.pet.buddy_surface.body.x - self.pet.buddy_surface.body.x.clamp(l.left, l.right)).abs()
                };
                dist(a).total_cmp(&dist(b))
            })
            .copied();
        let falling = if ground.is_none() { Some(ledges.to_vec()) } else { None };
        let parent_half = self.pet.art.as_ref().map_or(0.3, |a| a.body_half) * self.pet.size().0 * scale;
        let side = f.size * scale;
        let hands = (parent.x, parent.y - f.palm_height * scale);
        let cradle = |direction| {
            let (dx, dy) = f.cradle(direction);
            (parent.x + dx * scale, parent.y + dy * scale)
        };
        let cursor = native::cursor();
        let busy = self.pet_game_open_now() || self.pet.care.asleep;
        let f_family = self.pet_family().unwrap();
        let trust = f_family.trust_owner;
        let warm_after = f_family.wish.as_ref().map_or(3, |w| w.temperament.warm_after());
        let in_routine = self.has_routine();
        let stepping_toward = self.pet_is_approaching_solo(self.pet.buddy_surface.body.x);
        let hold_pose = self.pet_pose_frames("hold_companion").map(|(row, _)| row);
        let holding = hold_pose.is_some_and(|row| self.pet.care.emote.is_some_and(|e| e.row == row));
        let can_catch =
            hold_pose.is_some() && trust >= warm_after && !busy && !in_routine && !self.pet_world_airborne();
        let stage = &mut self.pet.buddy_surface;
        let dt = stage
            .last
            .replace(now)
            .map_or(0., |at| now.duration_since(at).as_secs_f32().min(0.05));
        if busy
            || !f.playing
            || stage.carry_side.is_some()
            || stage.ground.is_none()
            || f.turn == PlayTurn::Solo && stage.ball.as_ref().is_some_and(|b| now >= b.until)
        {
            stage.ball = None;
        }
        let body = &mut stage.body;
        let old = (body.x, body.y);
        let mut pat = false;
        let mut caught = false;
        let entering_path = f.pair_feet.is_some() && !stage.performing_path;
        stage.performing_path = f.pair_feet.is_some();
        if f.hug.is_none() {
            stage.hug_from = None;
        }
        if !holding {
            stage.carry_side = None;
        }
        stage.walking = false;
        if let Some(drag) = &mut stage.drag {
            if let Some((x, y)) = cursor {
                let dx = (x - drag.cursor.0) as f32;
                let dy = (y - drag.cursor.1) as f32;
                drag.moved |= dx.abs() + dy.abs() > 4. * scale;
                if drag.moved {
                    body.x = drag.start.0 + dx;
                    body.y = drag.start.1 + dy;
                    stage.ground = None;
                    stage.carry_side = None;
                }
            }
            if !native::left_down() {
                pat = !drag.moved;
                if drag.moved && can_catch && (body.x - hands.0).abs() < parent_half && (body.y - hands.1).abs() < side
                {
                    let direction = if drag.start.0 < parent.x { -1. } else { 1. };
                    (body.x, body.y) = cradle(direction);
                    stage.carry_side = Some(direction);
                    caught = true;
                }
                stage.drag = None;
            }
        } else if let Some([dx, dy]) = f.pair_feet {
            body.x = parent.x + dx * scale;
            body.y = parent.y + dy * scale;
            body.vx = 0.;
            body.vy = 0.;
            stage.ground = None;
            stage.anchor = None;
        } else if let Some(reach) = f.hug {
            let from = *stage
                .hug_from
                .get_or_insert_with(|| ((body.x - parent.x) / scale, (body.y - parent.y) / scale));
            let (dx, dy) = f.hug_feet(reach, from);
            body.x = parent.x + dx * scale;
            body.y = parent.y + dy * scale;
            body.vx = 0.;
            body.vy = 0.;
            stage.ground = None;
            stage.anchor = None;
        } else if let Some(direction) = stage.carry_side {
            (body.x, body.y) = cradle(direction);
        } else if let Some(l) = ledge {
            let r = match l.ground {
                Ground::Window(id) => crate::pet_windows::window(id),
                _ => None,
            };
            if let Some(rect) = r {
                let prev = stage.anchor.replace(rect.left).unwrap_or(rect.left);
                body.x += rect.left - prev;
            }
            if body.x < l.left || body.x > l.right || matches!(l.ground, Ground::Window(_)) && r.is_none() {
                stage.ground = None;
            } else {
                body.y = l.y;
                // The resting silhouette determines contact. Breathing, a gait change,
                // or an alternating frame must never move the destination.
                let shyness = if in_routine {
                    0.
                } else {
                    warm_after.saturating_sub(trust) as f32 * 0.09
                };
                let play_space = if stage.ball.is_some() { side * 0.82 } else { 0. };
                let gap = parent_half + side * (f.half_width + shyness) + 3. * scale + play_space;
                let sign = if body.x >= parent.x { 1. } else { -1. };
                let margin = side * f.half_width;
                let lo = l.left + margin;
                let hi = (l.right - margin).max(lo);
                let preferred = parent.x + sign * gap;
                let opposite = parent.x - sign * gap;
                let mut goal =
                    if stage.ball.is_none() && !(lo..=hi).contains(&preferred) && (lo..=hi).contains(&opposite) {
                        opposite
                    } else {
                        preferred.clamp(lo, hi)
                    };
                if f.crowded {
                    goal = f.station(parent.x, lo, hi, gap, scale, false);
                }
                if !in_routine
                    && let Some((x, until)) = stage.pat_target
                    && now < until
                {
                    goal = x.clamp(lo, hi);
                }
                if let Some(ball) = &mut stage.ball {
                    let radius = BALL * scale / 2.;
                    // Roll between the two players. The animal meets the ball with its
                    // front paws instead of chasing its centre through the other player.
                    let near = parent.x + sign * (f.hand.0 * scale + radius);
                    let far = body.x - sign * (side * f.half_width + radius);
                    let distance = ((far - near) * sign).max(0.);
                    let next = (ball.x + ball.speed * dt - near) * sign;
                    let travel = match f.turn {
                        PlayTurn::Receive(pass) => pass * distance,
                        _ => next.clamp(0., distance),
                    };
                    ball.x = near + sign * travel;
                    ball.pass = travel / distance.max(1.);
                    ball.height = f.ball_height(ball.pass, BALL / 2.);
                    if next >= distance {
                        ball.speed = -sign * 135. * scale;
                    } else if next <= 0. {
                        ball.speed = sign * 135. * scale;
                    }
                    stage.facing_left = sign > 0.;
                }
                if !busy && stage.ground == parent_ground {
                    stage.hop_target = None;
                    if stepping_toward && goal == preferred {
                        goal = (preferred + sign * side * 0.30).clamp(lo, hi);
                    }
                    let dx = goal - body.x;
                    // Ease into the owner's pace instead of sprinting, stopping
                    // and restarting every few pixels behind a slower walker.
                    let speed = if stepping_toward { 350. } else { 115. };
                    let delta = (dx * (1. - (-7. * dt).exp())).clamp(-dt * scale * speed, dt * scale * speed);
                    if dx.abs() > 0.6 * scale {
                        body.x += delta;
                        stage.stride_distance += delta.abs() / scale;
                        if dx.abs() > 2. * scale && dt > 0. {
                            stage.last_stride = Some(now);
                            stage.facing_left = dx < 0.;
                        }
                    }
                    stage.walking = stage
                        .last_stride
                        .is_some_and(|t| now.duration_since(t).as_millis() < 200);
                } else if !busy
                    && parent_ground.is_some()
                    && stage.hop_target != parent_ground
                    && parent.y < l.y
                    && l.y - parent.y < side * 1.5
                    && (body.x - parent.x).abs() < side * 2.
                {
                    stage.hop_target = parent_ground;
                    (body.vx, body.vy, _) = pet_world::hop(
                        (body.x, body.y),
                        (parent.x, parent.y),
                        pet_world::GRAVITY * scale,
                        side * 0.4,
                    );
                    stage.ground = None;
                }
            }
        } else {
            stage.ground = None;
            if let Some(ls) = falling
                && let Some(landing) = pet_world::fall(body, dt, pet_world::GRAVITY * scale, &ls, bounds, side * 0.3)
                && body.vy == 0.
            {
                stage.ground = Some(landing.ledge.ground);
                stage.anchor = None;
            }
        }
        stage.close_enough = stage.drag.is_none()
            && (stage.carry_side.is_some() || stage.ground.is_some() && stage.ground == parent_ground)
            && (body.x - parent.x).abs()
                <= parent_half + side * (f.half_width + 0.10) + 5. * scale + f.lane as f32 * f.spacing * scale
            && (body.y - parent.y).abs() < side;
        stage.moving = stage.ball.is_some()
            || stage.drag.is_some()
            || stage.ground.is_none() && stage.carry_side.is_none()
            || (body.x - old.0).abs() + (body.y - old.1).abs() > 0.1;

        let floating = stage.window.as_mut().unwrap();
        let face_owner = body.x >= parent.x;
        let facing_left = if stage.performing_path { f.facing_left } else if f.paired { face_owner } else { stage.facing_left };
        let draw_x = body.x + if face_owner { -f.lean * side } else { f.lean * side };
        let sprite_left = draw_x - side / 2.;
        // The toy has a bounded reach. Keep its drawing surface constant
        // while it rolls; resizing the native surface on every frame flickers.
        let width = if stage.ball.is_some() {
            4.2 * f.size
                + BALL
                + if f.crowded {
                    2. * f.spacing * (1 + f.lane) as f32
                } else {
                    0.
                }
        } else if f.treat.is_some() {
            2.4 * f.size
        } else {
            f.size
        };
        let left = draw_x - width * scale / 2.;
        let pos = [left.round(), (body.y - side * 0.96 - f.lift * scale).round()];
        let inset = (sprite_left - left) / scale;
        let ball = stage
            .ball
            .as_ref()
            .filter(|_| f.turn != PlayTurn::Watch)
            .map(|b| ((b.x - left) / scale - BALL / 2., f.size * 0.96 - BALL - b.height));
        if caught || entering_path || pos != floating.position {
            native::move_to(floating.hwnd, pos);
            floating.position = pos;
        }
        let row = f.row(facing_left);
        let opaque = cursor.is_some_and(|(x, y)| {
            let (u, v) = ((x as f32 - sprite_left) / side, (y as f32 - pos[1]) / side);
            (0.0..1.).contains(&u)
                && (0.0..1.).contains(&v)
                && f.art
                    .opaque_at(row, f.frame, u * f.art.cell_w as f32, v * f.art.cell_h as f32)
        });
        let on_ball = ball.zip(cursor).is_some_and(|((x, y), (cx, cy))| {
            let dx = (cx as f32 - pos[0]) / scale - x - BALL / 2.;
            let dy = (cy as f32 - pos[1]) / scale - y - BALL / 2.;
            dx * dx + dy * dy <= BALL * BALL / 4.
        });
        let through = !opaque && !on_ball && stage.drag.is_none();
        if through != floating.through {
            native::passthrough(floating.hwnd, through);
            floating.through = through;
        }
        let resized = floating.size != (width, f.size);
        floating.size = (width, f.size);
        if floating
            .win
            .update(cx, |v, w, cx| {
                if resized {
                    w.resize(size(px(width), px(f.size)));
                }
                if v.row != row
                    || v.inset != inset
                    || v.frame.treat != f.treat
                    || v.facing_left != facing_left
                    || v.ball != ball
                    || v.frame.frame != f.frame
                    || resized
                    || !std::sync::Arc::ptr_eq(&v.frame.art, &f.art)
                {
                    v.row = row;
                    v.facing_left = facing_left;
                    v.frame = f;
                    v.inset = inset;
                    v.ball = ball;
                    cx.notify();
                }
            })
            .is_err()
        {
            if !cx.windows().iter().any(|w| w.window_id() == floating.win.window_id()) {
                self.pet_close_buddy(cx);
            }
        }
        if caught {
            self.pet_play_emote("hold_companion");
        }
        if pat {
            self.pet_buddy_pat(cx);
        }
    }
}
