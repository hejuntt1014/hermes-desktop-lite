//! Device-owned companion. Only the bound pet conversation draws a requested asset.
use super::{Desktop, pet_controller::BubbleKind};
use crate::{
    i18n::is_english,
    pet::{PET_PROFILE, PetArt, SheetLayout},
    pet_family::{Answer, CHOICE_TIME, FIRST_WISH, Family, POSES, Stage, WISH_DUE, Wish},
};
use gpui::Context;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "pet_companion/art.rs"]
mod art;
use art::{BuddyArt, Load, count, drawing_request};

#[path = "pet_companion/desktop.rs"]
mod desktop;
pub(super) use desktop::BuddySurface;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PlayTurn {
    Solo,
    Watch,
    Receive(f32),
}

pub(super) enum DrawingState {
    Ready,
    Waiting(String),
    Unavailable,
}

#[path = "pet_companion/roster.rs"]
mod roster;
pub(super) use roster::Cast;

#[derive(Default)]
pub(super) struct Household {
    owner: String,
    tick: Option<Instant>,
    pub art: HashMap<String, BuddyArt>,
    fetching: HashSet<String>,
    next_request: Option<Instant>,
    pub mood: Option<(&'static str, Instant)>,
    pub error: Option<String>,
    pane: Option<PaneBuddy>,
    pub display_scale: f32,
    restore_after: HashMap<String, Instant>,
    checked_interrupted_drawing: bool,
    pub frame_clock: Option<Instant>,
    program_dir: Option<tempfile::TempDir>,
}

struct PaneBuddy {
    x: f32,
    y: f32,
    updated: Instant,
    walking: bool,
    facing_left: bool,
    met: bool,
}

impl Desktop {
    pub(super) fn pet_pane_buddy_position(&mut self, frame: &BuddyFrame, x: f32, y: f32, width: f32) -> (f32, f32) {
        let (w, _) = self.pet.size();
        let (target_x, target_y) = frame.standing_position(x, y, w, width);
        let now = Instant::now();
        let buddy = self.pet.household.pane.get_or_insert(PaneBuddy {
            x: target_x,
            y: target_y,
            updated: now,
            walking: false,
            facing_left: false,
            met: true,
        });
        let dt = now.duration_since(buddy.updated).as_secs_f32().min(0.08);
        buddy.updated = now;
        let (dx, dy) = (target_x - buddy.x, target_y - buddy.y);
        let distance = dx.hypot(dy);
        buddy.met = distance <= frame.size * 0.12 + 2.;
        buddy.walking = distance > if buddy.walking { 1. } else { 3. };
        if buddy.walking {
            let step = (1. - (-7. * dt).exp()).min(dt * 115. / distance);
            buddy.x += dx * step;
            buddy.y += dy * step;
            if dx.abs() > 2. {
                buddy.facing_left = dx < 0.;
            }
        }
        buddy.x = buddy.x.clamp(0., (width - frame.size).max(0.));
        if frame.paired {
            buddy.facing_left = buddy.x + frame.size / 2. >= x + w / 2.;
        }
        frame.paired_position(buddy.x, buddy.y, x + w / 2., y + frame.foot)
    }

    pub(super) fn pet_companion_present(&self) -> bool {
        self.settings.display.pet.show && self.pet_members().iter().any(|f| f.living() && !f.sheltered)
    }

    fn family_visible(&self) -> bool {
        self.settings.display.pet.show
            && self.pet_family().is_some_and(|f| f.living() && !f.sheltered)
            && self.pet_visible()
            && !self.pet.world.hidden
            && self.pet.household.owner == self.pet_slug()
    }

    pub(super) fn pet_can_coordinate(&self) -> bool {
        self.family_visible()
            && !self.pet.view.drag_active()
            && self.pet.world.clip.is_none()
            && (!self.pet_world_active() || self.pet.buddy_surface.available())
    }

    pub(super) fn pet_pose_available(&self, name: &str) -> bool {
        !self
            .settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .is_some_and(|s| s.pose_needs_companion(name))
            || self.pet_companion_present()
    }

    pub(super) fn pet_action_available(&self, name: &str) -> bool {
        if name == "family.play_all" {
            return self.settings.display.pet.show && self.visible_members().len() > 1;
        }
        !self.pet_action_needs_companion(name) || self.pet_companion_present()
    }

    pub(super) fn pet_meet_companion(&self) -> bool {
        if self.pet_world_active() {
            self.pet.buddy_surface.close_enough
        } else {
            self.pet_overlay_active() || self.pet.household.pane.as_ref().is_some_and(|buddy| buddy.met)
        }
    }

    pub(super) fn pet_buddy_left(&self) -> bool {
        self.pet_buddy_left_for(&self.pet.cast.current)
    }

    pub(super) fn pet_buddy_left_for(&self, id: &str) -> bool {
        if self.pet_world_active() {
            self.pet
                .member_surface(id)
                .is_some_and(|s| s.left_of(self.pet_buddy_scene().2.x))
        } else {
            self.pet
                .member_home(id)
                .and_then(|h| h.pane.as_ref())
                .is_some_and(|b| !b.facing_left)
        }
    }

    pub(super) fn pet_together(&mut self, which: crate::pet_behavior::Interaction, cx: &mut Context<Self>) -> bool {
        use crate::pet_behavior::Interaction::*;
        if !self.pet_can_coordinate() {
            return false;
        }
        if which == Share && self.pet_soul().vitals.share_treat().is_none() {
            self.pet_say(
                if is_english() {
                    "We're out of treats~"
                } else {
                    "零食袋空啦～"
                }
                .into(),
                None,
                BubbleKind::Info,
            );
            return false;
        }
        let f = self.pet_family_mut();
        let milestone = match which {
            Feed | Share => Some((&mut f.meals, &mut f.next_meal, 600)),
            Play => Some((&mut f.games, &mut f.next_play, 300)),
            Rest => Some((&mut f.rests, &mut f.next_rest, 900)),
            Nuzzle | Hug => None,
        };
        let mut first = false;
        if let Some((count, next, interval)) = milestone
            && f.active_secs >= *next
        {
            first = *count == 0;
            *count += 1;
            *next = f.active_secs + interval;
            f.trust_owner += 1;
        }
        if first && let Some(wish) = &f.wish {
            let (species, name) = (&wish.species, &wish.name);
            let act = match which {
                Feed | Share => "吃东西",
                Play => "玩耍",
                Rest => "休息",
                Nuzzle | Hug => "亲近",
            };
            let note = crate::i18n::format_text!(
                "你的{species}{name}在这台设备上第一次和你一起{act}。",
                "Your own {species} {name} just experienced its first {which:?} together with you on this device."
            );
            self.pet_brain_note(note, false);
        }
        if which == Play {
            let scale = self.pet.view.overlay.as_ref().map_or(1., |overlay| overlay.scale);
            self.pet.buddy_surface.toss(Instant::now(), scale);
        }
        self.schedule_save(cx);
        self.pet_repaint(cx);
        true
    }
    pub(super) fn pet_buddy_frame(&self) -> Option<BuddyFrame> {
        self.pet_buddy_frame_for(&self.pet.cast.current)
    }

    pub(super) fn pet_pair_geometry(&self, member: &str) -> Option<crate::pet_behavior::physics::Stage> {
        use crate::pet_behavior::physics::{Rig, Stage};
        let buddy = self.pet_buddy_frame_for(member)?;
        let parent = self.pet.art.as_ref()?;
        let (w, h) = self.pet.size();
        let (home, bounds) = if self.pet_world_active() {
            let scale = self.pet.view.overlay.as_ref()?.scale;
            let (_, _, body, _) = self.pet_buddy_scene();
            let [x, y] = self.pet.member_surface(member)?.feet();
            let bounds = super::pet_view::native::work_area(body.x, body.y - 1.).map(|(l, t, r, b)| {
                [
                    (l - body.x) / scale,
                    (t - body.y) / scale,
                    (r - body.x) / scale,
                    (b - body.y) / scale,
                ]
            });
            ([(x - body.x) / scale, (y - body.y) / scale], bounds)
        } else if !self.pet_overlay_active() {
            let owner = self.pet.view.pos?;
            let pane = self.pet.view.pane.get()?;
            let width = f32::from(pane.size.width);
            let x = owner.x + w * 0.5;
            let y = owner.y + buddy.foot;
            let (u, v) = self
                .pet
                .member_home(member)?
                .pane
                .as_ref()
                .map(|p| (p.x, p.y))
                .unwrap_or_else(|| buddy.standing_position(owner.x, owner.y, w, width));
            (
                [u + buddy.size * 0.5 - x, v + buddy.size * 0.96 - y],
                Some([-x, -y, width - x, f32::from(pane.size.height) - y]),
            )
        } else {
            let overlay = self.pet.view.overlay.as_ref()?;
            let width = overlay.window_size[0] / overlay.scale;
            let (u, v) = buddy.standing_position((width - w) * 0.5, 0., w, width);
            (
                [u + buddy.size * 0.5 - width * 0.5, v + buddy.size * 0.96 - buddy.foot],
                None,
            )
        };
        Some(Stage {
            home,
            bounds,
            rigs: [
                Rig {
                    half: w * parent.body_half,
                    height: h * parent.body_height,
                },
                Rig {
                    half: buddy.size * buddy.half_width,
                    height: buddy.size * buddy.painted_height,
                },
            ],
        })
    }

    pub(super) fn pet_buddy_frames(&self) -> Vec<BuddyFrame> {
        self.pet_members()
            .iter()
            .filter_map(|f| self.pet_buddy_frame_for(&f.id))
            .collect()
    }

    fn pet_buddy_frame_for(&self, id: &str) -> Option<BuddyFrame> {
        if !self.pet_visible() || self.pet.world.hidden {
            return None;
        }
        let family = self
            .pet_members()
            .iter()
            .find(|f| f.id == id && f.living() && !f.sheltered)?;
        let home = self.pet.member_home(id)?;
        let surface = self.pet.member_surface(id)?;
        let visible = self.visible_members();
        let lead = self
            .pet_routine_member()
            .filter(|v| visible.contains(v))
            .unwrap_or_else(|| visible[0].clone());
        let lane = if visible.len() <= 2 {
            visible.iter().position(|v| v == id)?
        } else if id == lead {
            0
        } else {
            1 + visible.iter().filter(|v| **v != lead).position(|v| v == id)?
        };
        let now = Instant::now();
        use crate::pet_behavior::Interaction::*;
        let physics = self.pet_physics_sample(Some(id));
        let cue = self.pet_contact_for(id);
        let turn = self.pet_group_ball(id, now);
        let progress = cue.map_or(0., |c| c.progress(now));
        let pose = cue
            .and_then(|c| c.activity)
            .map(|activity| match activity {
                Feed | Share if progress >= 0.40 => "eat",
                Rest => "rest",
                Play if turn == PlayTurn::Watch => "idle",
                Play => "move",
                _ => "idle",
            })
            .or_else(|| home.mood.filter(|(_, until)| *until > now).map(|(m, _)| m))
            .unwrap_or(if self.pet.care.asleep {
                "rest"
            } else if surface.walking || home.pane.as_ref().is_some_and(|b| b.walking) {
                "move"
            } else {
                "idle"
            });
        let prefix = if family.stage == Stage::Adult { "adult" } else { "young" };
        let key = format!("{prefix}-{pose}");
        let key = cue
            .and_then(|c| c.lesson.as_ref())
            .map_or(key, |id| format!("{prefix}-trick-{id}"));
        let key = physics.as_ref().map_or(key, |sample| match sample.companion_pose {
            crate::pet_behavior::physics::BuddyPose::Basic(p) => format!("{prefix}-{p}"),
            crate::pet_behavior::physics::BuddyPose::Trick(l) => l.asset(family.stage == Stage::Adult),
        });
        let drawings = &home.art;
        let pass = cue
            .filter(|c| c.activity == Some(Play))
            .map(|c| match turn {
                PlayTurn::Watch => 0.,
                PlayTurn::Receive(p) => p,
                PlayTurn::Solo => c.solo_ball_pass(now, surface.ball_pass()),
            })
            .unwrap_or(0.);
        let batting = (pass > 0.60)
            .then(|| drawings.get(&format!("{prefix}-trick-paw")))
            .flatten();
        let intended = batting.or_else(|| drawings.get(&key));
        let idle = drawings.get(&format!("{prefix}-idle"));
        let standing = idle
            .or_else(|| drawings.get(&format!("{prefix}-move")))
            .or_else(|| {
                if family.stage == Stage::Adult {
                    drawings.get("adult-portrait")
                } else {
                    drawings.get(&format!("look-{}", family.chosen))
                }
            })
            .or_else(|| drawings.get(&format!("{prefix}-rest")))?;
        let drawing = intended.unwrap_or(standing);
        let art = drawing.sprite.clone();
        let (w, h) = self.pet.size();
        let size = w.min(h) * if family.stage == Stage::Adult { 0.47 } else { 0.34 };
        let frame = if intended.is_none() && idle.is_none() {
            0
        } else if let Some(sample) = &physics {
            (sample.elapsed / 160) % art.cols
        } else if batting.is_some() {
            (((pass - 0.60) / 0.40) * (art.cols / 2) as f32).round() as u32
        } else if let Some(contact) = cue.filter(|c| c.activity != Some(Play)) {
            (now.saturating_duration_since(contact.started).as_millis() / 210) as u32 % art.cols
        } else if pose == "move" && self.pet_world_active() {
            ((surface.stride_distance / (size * 0.7)).fract() * art.cols as f32) as u32
        } else {
            home.frame_clock
                .map_or(0, |start| (start.elapsed().as_millis() / 180) as u32 % art.cols)
        };
        let standing = &standing.sprite;
        let touch = (progress * 4.).min((1. - progress) * 4.).min(1.);
        let lean = match cue.and_then(|c| c.activity) {
            Some(Nuzzle) => touch * (0.27 + 0.06 * (progress * 12.).sin()),
            _ => 0.,
        };
        let parent = self.pet.art.as_ref()?;
        let offset = w * parent.body_half + size * standing.body_half + 3.;
        let (hand_x, hand_y) = cue
            .and_then(|c| c.hand)
            .map(|(_, u, v)| ((u - 0.5) * w, (1. - parent.foot_gap - v) * h))
            .unwrap_or((w * parent.body_half, size * 0.3));
        let (lean, lift) = if cue.is_some_and(|c| c.paw()) {
            let (u, v) = drawing.paw;
            (
                touch * (offset - hand_x - size * (u - 0.5) + size * 0.045) / size,
                touch * (hand_y - size * (0.96 - v)).max(0.),
            )
        } else {
            (lean, 0.)
        };
        let treat = (matches!(cue.and_then(|c| c.activity), Some(Feed | Share)) && progress < 0.60).then(|| {
            let t = (1. - progress / 0.45).clamp(0., 1.);
            let mouth = size * standing.body_half * 0.90;
            (
                mouth + (offset - hand_x - mouth) * t,
                size * standing.body_height * 0.42 * (1. - t) + hand_y * t,
            )
        });
        let toy = (cue.and_then(|c| c.activity) == Some(Play) && turn != PlayTurn::Watch && !self.pet_world_active())
            .then_some(pass);
        Some(BuddyFrame {
            pair_feet: physics.map(|s| s.companion),
            hug: cue.and_then(|c| c.hug_reach(now)),
            palm_height: 0.38 * h * parent.body_height,
            playing: cue.and_then(|c| c.activity) == Some(Play),
            turn,
            member: id.to_owned(),
            lane,
            crowded: visible.len() > 1,
            spacing: w.min(h) * 0.49,
            toy,
            hand: (hand_x, hand_y),
            lean,
            lift,
            treat,
            paired: cue.is_some() || physics.is_some(),
            half_width: standing.body_half,
            painted_height: standing.body_height,
            reverse: drawing.reverse,
            art,
            frame,
            size,
            offset: offset + if toy.is_some() { size * 0.65 } else { 0. },
            facing_left: physics.map_or_else(|| home.pane.as_ref().is_some_and(|b| b.facing_left), |s| !s.facing_left),
            foot: h * (1. - self.pet.art.as_ref()?.foot_gap),
        })
    }

    pub(super) fn pet_buddy_pat(&mut self, cx: &mut Context<Self>) {
        if !self.family_visible() {
            return;
        }
        let f = self.pet_family_mut();
        if f.active_secs >= f.next_pat {
            f.trust_person += 1;
            f.next_pat = f.active_secs + 60;
        }
        let friendly = f
            .wish
            .as_ref()
            .is_some_and(|w| f.trust_person >= w.temperament.warm_after());
        self.pet.buddy_surface.react_to_pat(friendly);
        self.pet.household.mood = Some(("idle", Instant::now() + Duration::from_millis(500)));
        self.schedule_save(cx);
        self.pet_repaint(cx);
    }

    pub(super) fn pet_welcome_companion(&mut self, cx: &mut Context<Self>) {
        if self.pet.care.asleep || !self.pet_begin_welcome() {
            return;
        }
        let f = self.pet_family_mut();
        f.first_meeting_pending = false;
        if let Some(wish) = &f.wish {
            let name = &wish.name;
            let line = if is_english() {
                format!("Come meet {name}!")
            } else {
                format!("来认识一下{name}吧～")
            };
            self.pet_say(line, None, BubbleKind::Info);
        }
        self.schedule_save(cx);
        self.pet_repaint(cx);
    }

    pub(super) fn family_revisit(&mut self, cx: &mut Context<Self>) {
        let f = self.pet_family_mut();
        let stage = if f.id.is_empty() {
            Stage::Waiting
        } else if f.wish.is_none() {
            Stage::Wishing
        } else if f.drawings.iter().any(|s| s == "look-1") {
            Stage::Choosing
        } else {
            Stage::Sketching
        };
        f.enter(stage);
        self.household_retry();
        self.persist(cx);
        cx.notify();
    }

    pub(super) fn household_retry(&mut self) {
        self.pet.household.next_request = None;
        self.pet.household.error = None;
        self.pet.household.restore_after.clear();
    }

    pub(super) fn pet_companion_step_art(
        &mut self,
        step: &crate::pet_behavior::Step,
        cx: &mut Context<Self>,
    ) -> DrawingState {
        use crate::pet_behavior::{Interaction::*, Step};
        let adult = self.pet_family().is_some_and(|f| f.stage == Stage::Adult);
        let prefix = if adult { "adult" } else { "young" };
        let (asset, lesson) = match step {
            Step::Physics { physics } => {
                use crate::pet_behavior::physics::BuddyPose;
                let idle = self.pet_require_buddy_art(format!("{prefix}-idle"), None, cx);
                if !matches!(idle, DrawingState::Ready) {
                    return idle;
                }
                for pose in physics.beats.iter().filter_map(|beat| beat.companion_pose.as_ref()) {
                    let (key, lesson) = match pose {
                        BuddyPose::Basic(p) => (format!("{prefix}-{p}"), None),
                        BuddyPose::Trick(l) => (l.asset(adult), Some(l)),
                    };
                    let state = self.pet_require_buddy_art(key, lesson, cx);
                    if !matches!(state, DrawingState::Ready) {
                        return state;
                    }
                }
                return DrawingState::Ready;
            }
            Step::Trick { lesson, .. } => (lesson.asset(adult), Some(lesson)),
            Step::Together { together } => {
                let pose = match together {
                    Feed | Share => "eat",
                    Play => "move",
                    Rest => "rest",
                    Nuzzle | Hug => "idle",
                };
                (format!("{}-{pose}", if adult { "adult" } else { "young" }), None)
            }
            _ => return DrawingState::Ready,
        };
        self.pet_require_buddy_art(asset, lesson, cx)
    }

    fn pet_require_buddy_art(
        &mut self,
        asset: String,
        lesson: Option<&crate::pet_family::Lesson>,
        cx: &mut Context<Self>,
    ) -> DrawingState {
        if self.pet.household.art.contains_key(&asset) {
            return DrawingState::Ready;
        }
        let Some(f) = self.pet_family() else {
            return DrawingState::Unavailable;
        };
        if f.drawings.contains(&asset) {
            self.pet_family_load(&asset, Load::Restore, cx);
        } else {
            let paid = lesson.map_or(f.paid, |l| f.lessons.values().any(|known| known.trick == l.trick));
            let brain = &self.settings.display.pet.brain;
            if !brain.enabled || !brain.evolve || (!paid && !self.pet_can_draw_routine()) {
                self.pet_say(
                    if is_english() {
                        "Companion drawing needs evolution and an available allowance."
                    } else {
                        "小伙伴学动作需要开启宠物大脑、自我进化，并有可用额度。"
                    }
                    .into(),
                    None,
                    BubbleKind::Info,
                );
                return DrawingState::Unavailable;
            }
            if let Some(lesson) = lesson
                && f.lesson.is_none()
                && matches!(f.stage, Stage::Young | Stage::Adult)
            {
                self.pet_family_mut().lesson = Some(lesson.clone());
                self.pet.household.next_request = None;
                self.schedule_save(cx);
            }
        }
        DrawingState::Waiting(asset)
    }

    fn pet_member_beat(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !self.pet_visible() || !self.pet_share_ready() || self.pet.world.hidden {
            self.pet.household.tick = None;
            return;
        }
        let owner = self.pet_slug();
        if self.pet.household.owner != owner {
            self.pet.household = Household {
                owner,
                ..Default::default()
            };
        }
        self.pet.household.frame_clock.get_or_insert(now);
        let secs = self
            .pet
            .household
            .tick
            .replace(now)
            .map_or(0, |prev| now.duration_since(prev).as_secs());
        if secs > 12 {
            return;
        } // suspended or disconnected
        let brain = self.settings.display.pet.brain.clone();
        let soul = self.pet_soul();
        let ready = soul.persona.is_some() && brain.enabled && brain.evolve;
        // A fresh installation can import years of shared moves on its first sync.
        let old_friend = soul.announced_level > 0 || !soul.diary.is_empty() || !soul.evolutions.is_empty();
        let f = self.pet_family_mut();
        f.active_secs += secs;
        if !f.sheltered && (ready || f.living() || f.stage == Stage::Choosing) {
            f.stage_secs += secs;
        }
        let stage = f.stage;
        match stage {
            Stage::Waiting if ready && (old_friend || f.stage_secs >= FIRST_WISH) => {
                f.enter(Stage::Wishing);
            }
            Stage::Choosing if f.stage_secs >= CHOICE_TIME => {
                let choice = f.wish.as_ref().map_or(0, |wish| wish.preferred);
                f.choose(choice);
            }
            Stage::Young
                if ready
                    && !f.sheltered
                    && f.lesson.is_none()
                    && f.stage_secs >= 3 * 3600
                    && f.meals >= 2
                    && f.games >= 1
                    && f.rests >= 1 =>
            {
                f.paid = false;
                f.enter(Stage::Growing);
            }
            _ => {}
        }
        let changed = stage != f.stage;
        if f.stage == Stage::Wishing && f.active_secs >= WISH_DUE && ready && f.stage_secs >= 120 {
            let personality = self.pet_soul().persona.as_ref().map_or("", |p| p.personality.as_str());
            let wish = Wish::from_personality(personality, is_english());
            self.pet_accept_wish(wish, cx);
            return;
        }
        let autonomous = if f.living() && !f.sheltered && f.stage_secs > 45 && !self.pet.care.asleep {
            let f = self.pet_family().unwrap();
            if f.active_secs >= f.next_meal {
                Some(crate::pet_behavior::Interaction::Feed)
            } else if f.active_secs >= f.next_play {
                Some(crate::pet_behavior::Interaction::Play)
            } else if f.active_secs >= f.next_rest {
                Some(crate::pet_behavior::Interaction::Rest)
            } else {
                None
            }
        } else {
            None
        };
        self.pet_restore_family_art(now, cx);
        self.pet_resume_trick();
        if self.pet.cast.care.is_empty()
            && self.pet_family().is_some_and(|f| f.first_meeting_pending)
            && !self.pet_ui_busy()
        {
            self.pet_welcome_companion(cx);
        }
        if let Some(activity) = autonomous
            && self.pet.cast.care.is_empty()
            && !self.pet_ui_busy()
            && !self.pet_world_airborne()
            && self.pet_companion_present()
        {
            self.pet_start_care(activity);
        }
        if changed {
            self.persist(cx);
            cx.notify();
        }
    }

    fn pet_restore_family_art(&mut self, now: Instant, cx: &mut Context<Self>) {
        // Recovery is a read. It also works while drawing is paused or the pet is asleep.
        if !std::mem::replace(&mut self.pet.household.checked_interrupted_drawing, true)
            && let Some(asset) = self.pet_family().and_then(Family::recoverable_drawing)
        {
            self.pet_family_load(&asset, Load::Resume, cx);
            return;
        }
        let Some(f) = self.pet_family() else { return };
        if self.pet.household.fetching.is_empty() {
            let stage_prefix = if f.stage == Stage::Adult { "adult-" } else { "young-" };
            let next = f
                .drawings
                .iter()
                .filter(|asset| self.pet.household.restore_after.get(*asset).is_none_or(|at| now >= *at))
                .filter(|asset| {
                    self.pet
                        .household
                        .art
                        .get(*asset)
                        .is_none_or(|art| art.sprite.cell_w != self.family_pixels(asset))
                })
                .min_by_key(|asset| {
                    (
                        !asset.starts_with(stage_prefix),
                        !asset.ends_with("-move"),
                        !asset.ends_with("-idle"),
                    )
                })
                .cloned();
            if let Some(asset) = next {
                self.pet_family_load(&asset, Load::Restore, cx);
            }
        }
    }

    fn pet_member_request(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.pet_visible()
            || self.pet.world.hidden
            || self.pet_game_open_now()
            || self.pet.household.error.is_some()
            || !self.settings.display.pet.brain.evolve
            || self
                .pet
                .household
                .next_request
                .is_some_and(|next| Instant::now() < next)
        {
            return false;
        }
        let Some(f) = self.pet_family() else { return false };
        let ticket = f.id.clone();
        let wishing = f.stage == Stage::Wishing;
        // Deciding what to raise is a waking activity. Preparing art for an
        // existing wish, lesson or growth stage can continue while she rests.
        if wishing && self.pet.care.asleep {
            return false;
        }
        let prompt = if wishing {
            format!(
                r#"A private thought for your life on this device: what little animal would YOU love to raise? Choose its species and name, its temperament (shy, curious or playful), two distinct looks, which you prefer (index 0 or 1), and why it matters to you. Speak in your usual language. No image calls yet. Return <pet>{{"companion":{{"ticket":"{ticket}","wish":{{"species":"…","name":"…","reason":"…","looks":["…","…"],"preferred":0,"temperament":"curious"}}}}}}</pet>."#
            )
        } else {
            if f.living() && f.sheltered && !f.reserved {
                return false;
            }
            let Some(asset) = f.missing() else { return false };
            if self.pet.household.fetching.contains(&asset) {
                return false;
            }
            let Some(wish) = &f.wish else { return false };
            if f.requires_slot()
                && self.settings.display.pet.brain.evolutions_left(
                    self.settings.display.pet.souls[&self.pet_slug()]
                        .evolution_slots_used(chrono::Utc::now().timestamp())
                        .saturating_sub(usize::from(f.reserved)),
                ) == Some(0)
            {
                return false;
            }
            if !self.pet.skills.evolution_installed() {
                return false;
            }
            let path = self.family_remote(&ticket, &asset);
            let reference = f.reference(&asset).map(|id| self.family_remote(&ticket, &id));
            let concept = &wish.looks[if asset == "look-1" {
                1
            } else if asset == "look-0" {
                0
            } else {
                f.chosen
            }];
            let portrait = if asset == "adult-portrait" {
                "the same animal fully grown, with mature proportions natural for its species and its familiar markings"
            } else {
                "one isolated full body portrait"
            };
            let basic_detail = POSES
                .iter()
                .find(|(id, ..)| asset.ends_with(&format!("-{id}")))
                .map_or(portrait, |(_, desc, _)| desc);
            let lesson = f.drawing_lesson(&asset);
            let detail = lesson.map_or(basic_detail, |l| l.drawing.as_str());
            let spec = serde_json::json!({"output":path,"reference":reference,"animal":format!("{}: {}",wish.species,concept),
                "adult":asset.starts_with("adult-"),"action":detail,"frames":lesson.map_or(count(&asset),|l|l.frames)});
            drawing_request(&ticket, &asset, &wish.name, &spec)
        };
        let pending = f.missing();
        let reserve = !wishing && f.requires_slot();
        let files = if wishing {
            Vec::new()
        } else {
            match self.pet.household.drawing_program() {
                Ok(path) => vec![path],
                Err(error) => {
                    self.pet.household.error = Some(error.to_string());
                    return false;
                }
            }
        };
        if !self.pet_brain_tell(prompt, files, cx) {
            return false;
        }
        self.pet.cast.job = Some((ticket, pending));
        if reserve {
            self.pet_family_mut().reserved = true;
            self.persist(cx);
        }
        self.pet.household.next_request = Some(Instant::now() + Duration::from_secs(if wishing { 120 } else { 600 }));
        true
    }

    pub(super) fn pet_handle_family_job(&mut self, answer: Option<&Answer>, cx: &mut Context<Self>) -> bool {
        let Some((member, asset)) = self.pet.cast.job.take() else {
            return false;
        };
        if answer.is_some_and(|a| a.ticket != member || a.care.is_some() || (a.asset.is_some() && a.asset != asset)) {
            // The command can still address another animal; recover the issued file separately.
            self.with_member(&member, |this| {
                if let Some(asset) = asset.as_deref() {
                    this.pet_family_load(asset, Load::Resume, cx);
                }
            });
            return false;
        }
        self.with_member(&member, |this| {
            if let Some(asset) = asset {
                if this.pet_family().and_then(Family::recoverable_drawing).as_deref() == Some(asset.as_str()) {
                    this.pet_family_load(&asset, Load::Receive(answer.and_then(|a| a.error.clone())), cx);
                }
            } else {
                this.pet_member_answer(answer, cx);
            }
        });
        true
    }

    fn pet_member_answer(&mut self, answer: Option<&Answer>, cx: &mut Context<Self>) {
        let Some(answer) = answer else { return };
        let Some(f) = self.pet_family() else { return };
        if answer.ticket != f.id {
            return;
        }
        if let Some(care) = answer.care {
            use crate::pet_family::CareCommand::*;
            match care {
                Shelter | Recall if f.living() => {
                    self.pet_family_mut().sheltered = care == Shelter;
                    self.pet_recall_buddy(cx);
                }
                Defer if matches!(f.stage, Stage::Wishing | Stage::Sketching | Stage::Choosing) => {
                    self.pet_family_mut().enter(Stage::Deferred)
                }
                Revisit if f.stage == Stage::Deferred => {
                    self.family_revisit(cx);
                }
                Rename if f.wish.is_some() => {
                    let Some(name) = answer.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) else {
                        return;
                    };
                    self.pet_family_mut().wish.as_mut().unwrap().name = name.chars().take(32).collect();
                }
                Choose if f.stage == Stage::Choosing => {
                    let choice = answer
                        .choice
                        .or_else(|| f.wish.as_ref().map(|w| w.preferred))
                        .unwrap_or(0);
                    self.pet_family_mut().choose(choice);
                }
                Feed | Share | Play | Rest | Nuzzle | Hug if f.living() && !f.sheltered => {
                    use crate::pet_behavior::Interaction as I;
                    let action = match care {
                        Feed => I::Feed,
                        Share => I::Share,
                        Play => I::Play,
                        Rest => I::Rest,
                        Hug => I::Hug,
                        _ => I::Nuzzle,
                    };
                    self.queue_member_care(vec![answer.ticket.clone()], action);
                }
                _ => return,
            }
            self.persist(cx);
            self.pet_repaint(cx);
            return;
        }
        if f.stage == Stage::Wishing {
            if let Some(wish) = answer.wish.as_ref().filter(|wish| wish.valid()) {
                self.pet_accept_wish(wish.clone(), cx);
            }
        } else if let Some(asset) = answer
            .asset
            .as_deref()
            .filter(|a| f.recoverable_drawing().as_deref() == Some(*a))
        {
            self.pet_family_load(asset, Load::Receive(answer.error.clone()), cx);
        }
    }

    fn pet_accept_wish(&mut self, wish: Wish, cx: &mut Context<Self>) {
        self.pet_say(wish.reason.clone(), None, BubbleKind::Info);
        let family = self.pet_family_mut();
        family.wish = Some(wish);
        family.enter(Stage::Sketching);
        self.pet.household.next_request = None;
        self.persist(cx);
        cx.notify();
    }
}

pub(super) fn treat(x: f32, y: f32, side: f32) -> gpui::Div {
    use gpui::{div, prelude::*, px, rgb};
    let r = (side * 0.058).max(3.);
    div()
        .absolute()
        .left(px(x - r))
        .top(px(y - r))
        .size(px(r * 2.))
        .rounded(px(r * 0.55))
        .bg(rgb(0xf3bf72))
        .border_1()
        .border_color(rgb(0xa46731))
}

#[derive(Clone)]
pub(super) struct BuddyFrame {
    pub hug: Option<f32>,
    pub pair_feet: Option<[f32; 2]>,
    palm_height: f32,
    pub playing: bool,
    pub turn: PlayTurn,
    pub member: String,
    pub lane: usize,
    pub crowded: bool,
    spacing: f32,
    pub lean: f32,
    pub lift: f32,
    pub toy: Option<f32>,
    pub hand: (f32, f32),
    pub treat: Option<(f32, f32)>,
    pub paired: bool,
    pub half_width: f32,
    pub painted_height: f32,
    pub art: Arc<PetArt>,
    pub frame: u32,
    pub size: f32,
    pub offset: f32,
    pub facing_left: bool,
    reverse: bool,
    pub foot: f32,
}
impl BuddyFrame {
    // Coordinates are relative to the owner's feet, in logical pixels. Both
    // surfaces use the same belly support point as a hand-delivered catch.
    fn cradle(&self, direction: f32) -> (f32, f32) {
        (
            direction * 0.48 * self.half_width * self.size,
            -self.palm_height + 0.51 * self.painted_height * self.size,
        )
    }

    fn hug_feet(&self, t: f32, from: (f32, f32)) -> (f32, f32) {
        let reach = t * t * (3. - 2. * t);
        let (x, y) = self.cradle(if from.0 < 0. { -1. } else { 1. });
        let arc = 4. * t * (1. - t) * self.size * 0.38;
        (from.0 + (x - from.0) * reach, from.1 + (y - from.1) * reach - arc)
    }

    fn paired_position(&self, left: f32, top: f32, center: f32, feet: f32) -> (f32, f32) {
        if let Some([dx, dy]) = self.pair_feet {
            return (center + dx - self.size * 0.5, feet + dy - self.size * 0.96);
        }
        let Some(progress) = self.hug else { return (left, top) };
        let (dx, dy) = self.hug_feet(
            progress,
            (left + self.size / 2. - center, top + self.size * 0.96 - feet),
        );
        (center + dx - self.size / 2., feet + dy - self.size * 0.96)
    }

    pub fn position(&self, x: f32, y: f32, w: f32, width: f32) -> (f32, f32) {
        let (left, top) = self.standing_position(x, y, w, width);
        self.paired_position(left, top, x + w / 2., y + self.foot)
    }

    pub fn ball_height(&self, pass: f32, radius: f32) -> f32 {
        (self.hand.1 - radius).max(0.) * (1. - pass).powi(3) + self.size * 0.22 * pass.powi(4)
    }

    pub fn pane_ball_at(&self, left: f32, owner_center: f32, radius: f32) -> Option<(f32, f32)> {
        let pass = self.toy?;
        let center = left + self.size * 0.5;
        let side = if center >= owner_center { 1. } else { -1. };
        let hand = owner_center + side * (self.hand.0 + radius);
        let paw = center - side * (self.size * self.half_width + radius);
        Some((
            hand + side * ((paw - hand) * side).max(0.) * pass - left - radius,
            self.size * 0.96 - 2. * radius - self.ball_height(pass, radius),
        ))
    }

    pub fn treat_at(&self, left: bool) -> Option<(f32, f32)> {
        let (dx, height) = self.treat?;
        Some((self.size * 0.5 + if left { -dx } else { dx }, self.size * 0.96 - height))
    }
    pub fn row(&self, left: bool) -> usize {
        usize::from((left ^ self.reverse) && self.art.rows > 1)
    }
    /// Allocate alternating places around the owner; pack onto the open side at an edge.
    pub fn station(&self, center: f32, lo: f32, hi: f32, gap: f32, scale: f32, prefer_left: bool) -> f32 {
        if !self.crowded {
            let sign = if prefer_left { -1. } else { 1. };
            let a = center + sign * gap;
            let b = center - sign * gap;
            return if !(lo..=hi).contains(&a) && (lo..=hi).contains(&b) {
                b
            } else {
                a.clamp(lo, hi)
            };
        }
        let stride = self.spacing * scale;
        let room = |distance: f32| {
            if distance < gap {
                0
            } else {
                1 + ((distance - gap) / stride) as usize
            }
        };
        let right = room(hi - center);
        let left = room(center - lo);
        let paired = 2 * right.min(left);
        let (sign, n) = if self.lane < paired {
            (if self.lane % 2 == 0 { 1. } else { -1. }, self.lane / 2)
        } else {
            (
                if right >= left { 1. } else { -1. },
                right.min(left) + self.lane - paired,
            )
        };
        (center + sign * (gap + n as f32 * stride)).clamp(lo, hi)
    }

    fn standing_position(&self, x: f32, y: f32, w: f32, width: f32) -> (f32, f32) {
        let center = x + w * 0.5;
        let margin = self.size * 0.5;
        let place = self.station(center, margin, (width - margin).max(margin), self.offset, 1., false);
        let left = place - margin - (place - center).signum() * self.lean * self.size;
        (
            left.clamp(0., (width - self.size).max(0.)),
            y + self.foot - self.size * 0.96 - self.lift,
        )
    }
}
