//! Run an authored sequence on the same ground, clock and body as desktop play.
use super::super::pet_companion::DrawingState;
use super::super::pet_habits::world_play;
use super::*;
use crate::pet_behavior::physics::{Clip, Sample};
use crate::pet_behavior::{Interaction, Step, Surface, Target};
use crate::pet_family::Lesson;

pub(super) enum Drawing {
    Owner(String),
    Companion(String, String),
}

pub(super) struct Performance {
    look: String,
    manual: bool,
    prepared: bool,
    id: Option<String>,
    pub(super) needs_companion: bool,
    members: Vec<String>,
    steps: std::collections::VecDeque<Step>,
    rendezvous: Option<Instant>,
    phase: Option<Phase>,
}

enum Phase {
    Trick(Lesson, Option<String>),
    Meet(crate::pet_behavior::Interaction, Instant),
    Travel {
        pose: String,
        target: Target,
        stride: f32,
        ahead: f32,
    },
    Hold {
        pose: Option<String>,
        until: Instant,
    },
    Desktop(Option<Ground>),
    Contact(Contact),
    Physics {
        clip: Clip,
        started: Instant,
        ms: u32,
    },
}

pub(in super::super) struct Contact {
    pub activity: Option<Interaction>,
    pub lesson: Option<String>,
    owner_pose: Option<String>,
    pub started: Instant,
    pub hand: Option<(u32, f32, f32)>,
    length: Duration,
}

impl Contact {
    pub fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.started).as_secs_f32() / self.length.as_secs_f32()).min(1.)
    }
    fn ball_turn<'a>(&self, members: &'a [String], now: Instant) -> Option<(&'a str, f32)> {
        if self.activity != Some(Interaction::Play) || members.len() < 2 {
            return None;
        }
        let turns = self.progress(now) * members.len() as f32;
        let index = (turns as usize).min(members.len() - 1);
        let pass = 1. - (2. * (turns - index as f32) - 1.).abs();
        Some((&members[index], pass))
    }
    pub fn solo_ball_pass(&self, now: Instant, physical: Option<f32>) -> f32 {
        physical.unwrap_or_else(|| 1. - (2. * (self.progress(now) * 5.).fract() - 1.).abs())
    }

    pub fn hug_reach(&self, now: Instant) -> Option<f32> {
        (self.activity == Some(Interaction::Hug)).then(|| {
            let p = self.progress(now);
            (p.min(1. - p) / 0.18).clamp(0., 1.)
        })
    }
    pub fn paw(&self) -> bool {
        self.lesson.as_deref() == Some("paw")
    }
}

const NUZZLE: &str = "companion_greeting";
const VISIT: &str = "cursor_visit";
const PATROL: &str = "window_patrol";

fn welcome() -> Vec<Step> {
    vec![
        Step::Pose {
            pose: "wave".into(),
            ms: 850,
        },
        Step::Together {
            together: Interaction::Nuzzle,
        },
        Step::Pose {
            pose: "wave".into(),
            ms: 900,
        },
    ]
}

fn routine(id: &str) -> Option<Vec<Step>> {
    let travel = |pose: &str, to, stride| Step::Travel {
        pose: pose.into(),
        to,
        stride: Some(stride),
    };
    let show = |pose: &str, ms| Step::Pose { pose: pose.into(), ms };
    Some(match id {
        "crawl" => vec![travel("crawl", Target::Cursor, 0.45), show("think", 900)],
        NUZZLE | "offer_paw" => vec![Step::Trick {
            lesson: Lesson {
                trick: "paw".into(),
                drawing: "Face right, extend one front paw toward the owner's lowered hand, pause, then retract it."
                    .into(),
                frames: 4,
            },
            owner_pose: None,
        }],
        "hold_companion" => vec![Step::Together {
            together: Interaction::Hug,
        }],
        "family.call" => vec![show("wave", 950), Step::Wait { wait_ms: 450 }],
        "family.welcome" => welcome(),
        id if id.starts_with("family.") => vec![Step::Together {
            together: match id {
                "family.feed" => Interaction::Feed,
                "family.play" | "family.play_all" => Interaction::Play,
                "family.share" => Interaction::Share,
                "family.nuzzle" => Interaction::Nuzzle,
                _ => return None,
            },
        }],
        VISIT => vec![
            travel("run", Target::Cursor, 1.),
            Step::Wait { wait_ms: 350 },
            show("wave", 1200),
        ],
        PATROL => vec![
            Step::Desktop {
                desktop: "windows".into(),
            },
            travel("run", Target::RightEdge, 0.85),
            travel("run", Target::LeftEdge, 0.85),
            show("sit", 1800),
        ],
        _ => return None,
    })
}

impl Desktop {
    pub(in super::super) fn pet_action_needs_companion(&self, name: &str) -> bool {
        let soul = self.settings.display.pet.souls.get(&self.pet_slug());
        let paired_pose = |pose: &str| soul.is_some_and(|s| s.pose_needs_companion(pose));
        let paired_step = |step: &Step| match step {
            Step::Together { .. } | Step::Trick { .. } | Step::Physics { .. } => true,
            Step::Travel { pose, .. } | Step::Pose { pose, .. } => paired_pose(pose),
            _ => false,
        };
        if let Some(custom) = soul
            .and_then(|s| s.behaviors.get(name))
            .or_else(|| crate::pet_behavior::bundled().get(name))
        {
            return paired_pose(name) || custom.needs_companion || custom.steps.iter().any(paired_step);
        }
        name.starts_with("family.")
            || paired_pose(name)
            || routine(name).is_some_and(|steps| steps.iter().any(paired_step))
    }

    pub(in super::super) fn pet_behavior(&self, id: &str) -> Option<Vec<Step>> {
        if let Some(custom) = self
            .settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .and_then(|s| s.behaviors.get(id))
            .or_else(|| crate::pet_behavior::bundled().get(id))
        {
            return (!custom.steps.is_empty()).then(|| custom.steps.clone());
        }
        if id == "crawl" && !self.pet.move_rows.contains_key(id) {
            return None;
        }
        routine(id).or_else(|| {
            self.settings.display.pet.souls.get(&self.pet_slug())?.motion(id)?;
            Some(vec![Step::Travel {
                pose: id.into(),
                to: Target::Ahead,
                stride: None,
            }])
        })
    }

    pub(in super::super) fn pet_routine_labels(&self) -> Vec<(String, String)> {
        let mut labels = std::collections::BTreeMap::from([
            (
                NUZZLE.into(),
                if is_english() {
                    "Greet my companion"
                } else {
                    "跟小伙伴碰爪"
                }
                .into(),
            ),
            (
                VISIT.to_owned(),
                if is_english() {
                    "Visit the cursor"
                } else {
                    "找鼠标打招呼"
                }
                .to_owned(),
            ),
            (
                PATROL.to_owned(),
                if is_english() { "Window patrol" } else { "巡视窗沿" }.to_owned(),
            ),
        ]);
        for (id, routine) in crate::pet_behavior::bundled() {
            labels.insert(id.clone(), crate::i18n::text(&routine.label).to_owned());
        }
        if let Some(soul) = self.settings.display.pet.souls.get(&self.pet_slug()) {
            for (id, routine) in &soul.behaviors {
                if routine.steps.is_empty() {
                    labels.remove(id);
                } else {
                    labels.insert(id.clone(), routine.label.clone());
                }
            }
        }
        labels.into_iter().collect()
    }

    pub(in super::super) fn pet_physics_sample(&self, member: Option<&str>) -> Option<Sample<'_>> {
        let run = self.pet.world.performance.as_ref()?;
        if member.is_some_and(|id| !run.members.iter().any(|m| m == id)) {
            return None;
        }
        match run.phase.as_ref()? {
            Phase::Physics { clip, ms, .. } => Some(clip.sample(*ms)),
            _ => None,
        }
    }

    pub(in super::super) fn pet_contact_for(&self, id: &str) -> Option<&Contact> {
        let run = self.pet.world.performance.as_ref()?;
        if !run.members.iter().any(|v| v == id) {
            return None;
        }
        match run.phase.as_ref()? {
            Phase::Contact(contact) => Some(contact),
            _ => None,
        }
    }

    pub(in super::super) fn pet_group_ball(&self, id: &str, now: Instant) -> super::super::pet_companion::PlayTurn {
        use super::super::pet_companion::PlayTurn::*;
        let Some(run) = self.pet.world.performance.as_ref() else {
            return Solo;
        };
        let Some(Phase::Contact(cue)) = run.phase.as_ref() else {
            return Solo;
        };
        match cue.ball_turn(&run.members, now) {
            Some((player, pass)) if player == id => Receive(pass),
            Some(_) if run.members.iter().any(|v| v == id) => Watch,
            _ => Solo,
        }
    }

    fn pet_members_met(&mut self, ids: &[String], cx: &mut Context<Self>) -> bool {
        let mut met = true;
        for id in ids {
            let arrived = self.with_member(id, |this| {
                if this.pet_can_coordinate() && this.pet_meet_companion() {
                    return true;
                }
                this.pet_rendezvous(cx);
                false
            });
            met &= arrived == Some(true);
        }
        met
    }

    pub(in super::super) fn pet_routine_member(&self) -> Option<String> {
        let run = self
            .pet
            .world
            .performance
            .as_ref()
            .or_else(|| self.pet.world.learning.as_ref().map(|(_, r)| r))?;
        run.members.first().cloned()
    }

    pub(in super::super) fn pet_begin_group(&mut self, activity: Interaction, ids: &[String]) -> bool {
        if !self.pet_begin_pair(vec![Step::Together { together: activity }]) {
            return false;
        }
        self.pet.world.performance.as_mut().unwrap().members = ids.to_vec();
        true
    }

    pub(in super::super) fn pet_start_care(&mut self, activity: crate::pet_behavior::Interaction) {
        self.pet_begin_pair(vec![Step::Together { together: activity }]);
    }

    pub(in super::super) fn pet_begin_welcome(&mut self) -> bool {
        self.pet_begin_pair(welcome())
    }

    fn pet_begin_pair(&mut self, steps: Vec<Step>) -> bool {
        if self.pet_can_coordinate()
            && self.pet.world.performance.is_none()
            && self.pet.world.learning.is_none()
            && (!self.pet_world_active() || self.pet.world.mode == Mode::Grounded && self.pet.world.walk.is_none())
            && !self.pet_game_open_now()
        {
            self.pet.world.performance = Some(Performance {
                look: self.pet_look(),
                manual: false,
                id: None,
                prepared: false,
                members: vec![self.pet.cast.current.clone()],
                needs_companion: true,
                rendezvous: Some(Instant::now() + Duration::from_secs(15)),
                phase: None,
                steps: steps.into(),
            });
            return true;
        }
        false
    }

    pub(in super::super) fn pet_stop_routine(&mut self) {
        self.pet.buddy_surface.stop_play();
        self.pet.world.performance = None;
        self.pet.world.learning = None;
        self.pet.world.walk = None;
        self.pet.world.showing_until = None;
    }

    pub(in super::super) fn pet_preview_frames(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.pet_action_available(name) {
            return;
        }
        if self.pet_world_active() && !self.pet_world_interrupt(cx) {
            return;
        }
        self.pet_stop_routine();
        self.pet_play_emote(name);
        self.pet_repaint(cx);
    }

    pub(in super::super) fn pet_request_manual_action(&mut self, name: &str) -> bool {
        if self.pet_action_needs_companion(name) && self.pet.household.error.is_some() {
            self.household_retry();
        }
        let started = self.pet_request_action(name);
        if started && let Some(run) = self.pet.world.performance.as_mut() {
            run.manual = true;
        }
        started
    }

    pub(in super::super) fn pet_request_action(&mut self, name: &str) -> bool {
        if !self.pet_action_available(name)
            || self.pet.world.performance.is_some()
            || self.pet.world.learning.is_some()
            || self.pet_game_open_now()
        {
            return false;
        }
        if let Some(kind) = world_play(name) {
            return self.pet_world_try(kind);
        }
        if let Some(steps) = self.pet_behavior(name) {
            if self.pet_world_active() && (self.pet.world.mode != Mode::Grounded || self.pet.world.walk.is_some())
                || !self.pet_world_active() && steps.iter().any(Step::needs_desktop)
            {
                return false;
            }
            self.pet_wake_up();
            self.pet.care.emote = None;
            self.pet.world.performance = Some(Performance {
                look: self.pet_look(),
                manual: false,
                id: Some(name.to_owned()),
                prepared: false,
                members: if name == "family.play_all" {
                    self.visible_members()
                } else if self.pet_action_needs_companion(name) {
                    vec![self.pet.cast.current.clone()]
                } else {
                    vec![]
                },
                needs_companion: self.pet_action_needs_companion(name),
                rendezvous: self
                    .pet_action_needs_companion(name)
                    .then(|| Instant::now() + Duration::from_secs(15)),
                steps: steps.into(),
                phase: None,
            });
            return true;
        }
        if self.pet_pose_frames(name).is_none() {
            return false;
        }
        self.pet_play_emote(name);
        true
    }

    /// Advance by at most one tick's distance, finishing exactly on the target.
    pub(super) fn pet_advance(&mut self, to: f32, step: f32, metrics: Metrics, cx: &mut Context<Self>) -> bool {
        let body = &self.pet.world.body;
        let dx = to - body.x;
        let arrived = dx.abs() <= step.max(0.5);
        let x = if arrived { to } else { body.x + dx.signum() * step };
        if dx != 0. {
            self.pet.world.facing_left = dx < 0.;
            self.pet_place_feet(x, self.pet.world.body.y, metrics, cx);
            self.pet.world.moving = true;
        }
        arrived
    }

    fn begin_step(
        &mut self,
        step: Step,
        member: Option<&str>,
        metrics: Option<Metrics>,
        now: Instant,
    ) -> Option<Phase> {
        match step {
            Step::Physics { physics } => {
                let stage = self.pet_pair_geometry(member?)?;
                Some(Phase::Physics {
                    clip: Clip::new(physics, stage),
                    started: now,
                    ms: 0,
                })
            }
            Step::Trick { lesson, owner_pose } => Some(Phase::Trick(lesson, owner_pose)),
            Step::Together { together } => Some(Phase::Meet(together, now + Duration::from_secs(12))),
            Step::Travel { pose, to, stride } => {
                let metrics = metrics?;
                if pose != "run" && !self.pet.move_rows.contains_key(&pose) {
                    return None;
                }
                let w = &self.pet.world;
                let surface = match w.ground? {
                    Ground::Floor(_) => Surface::Ground,
                    Ground::Window(_) => Surface::WindowTop,
                };
                let default_stride = match self
                    .settings
                    .display
                    .pet
                    .souls
                    .get(&self.pet_slug())
                    .and_then(|s| s.motion(&pose))
                {
                    Some(gait) => gait.stride_on(surface)?,
                    None => 1.,
                };
                let stride = stride.unwrap_or(default_stride);
                let ahead = w.body.x + (if w.facing_left { -1. } else { 1. }) * 6. * metrics.half;
                Some(Phase::Travel {
                    pose,
                    target: to,
                    stride,
                    ahead,
                })
            }
            Step::Pose { pose, ms } => {
                // A missing learned drawing must not turn a seated or eating step into a jump.
                if crate::pet_life::pose(&pose).is_some() && !self.pet.move_rows.contains_key(&pose) {
                    return None;
                }
                self.pet_pose_frames(&pose)?;
                Some(Phase::Hold {
                    pose: Some(pose),
                    until: now + Duration::from_millis(ms.into()),
                })
            }
            Step::Wait { wait_ms } => Some(Phase::Hold {
                pose: None,
                until: now + Duration::from_millis(wait_ms.into()),
            }),
            Step::Desktop { desktop } if desktop == "windows" => {
                self.pet_visit_ledge(metrics?).map(|g| Phase::Desktop(Some(g)))
            }
            Step::Desktop { desktop } => self
                .pet_world_try(world_play(&desktop)?)
                .then_some(Phase::Desktop(None)),
        }
    }

    fn pet_visit_ledge(&mut self, metrics: Metrics) -> Option<Ground> {
        if !self.settings.display.pet.play.windows {
            return None;
        }
        let world = &self.pet.world;
        let (x, y) = (world.body.x, world.body.y);
        let height = self.pet.art.as_ref()?.body_height * metrics.h;
        let (ledge, target) = world
            .ledges
            .iter()
            .filter(|l| matches!(l.ground, Ground::Window(_)))
            .filter(|l| l.right - l.left >= metrics.half * 2.)
            .filter_map(|l| {
                let to = x.clamp(l.left + metrics.half, l.right - metrics.half);
                world
                    .screens
                    .iter()
                    .any(|(_, s)| s.contains(to, l.y) && l.y - height >= s.top)
                    .then_some((*l, to))
            })
            .min_by(|(a, ax), (b, bx)| (ax - x).hypot(a.y - y).total_cmp(&(bx - x).hypot(b.y - y)))?;
        if world.ground != Some(ledge.ground) || (ledge.y - y).abs() > 2. || (target - x).abs() > metrics.half {
            let (left, right, _) = self.pet_walkable(metrics)?;
            self.pet.world.walk = Some(Walk {
                to: target.clamp(left, right.max(left)),
                then: Next::Hop(target, ledge.y),
                carry: false,
            });
        }
        Some(ledge.ground)
    }

    fn pet_low_hand(&self, paw: bool) -> Option<(u32, f32, f32)> {
        let &(row, frames) = self
            .pet
            .move_rows
            .get("offer_paw")
            .or_else(|| self.pet.move_rows.get("crawl"))?;
        let parent = self.pet.art.as_ref()?;
        let full = frames / 2;
        let (u, v) = parent.low_reach(row, full, 0.69);
        if paw
            && full > 0
            && let Some(buddy) = self.pet_buddy_frame()
        {
            // A tall animal cannot lower a raised paw through the floor. Meet
            // it on the preceding, higher hand pose and let it reach up.
            if (1. - parent.foot_gap - v) * self.pet.size().1 < buddy.size * 0.35 {
                let (x, y) = parent.low_reach(row, full - 1, 0.54);
                if y < v {
                    return Some((full - 1, x, y));
                }
            }
        }
        Some((full, u, v))
    }

    fn pet_contact_pose(&self, cue: &Contact, now: Instant, members: &[String]) -> Pose {
        if let Some(name) = &cue.owner_pose
            && let Some((row, frames)) = self.pet_pose_frames(name)
        {
            // Both strips complete two cycles on the same clock, even with different frame counts.
            let frame = ((cue.progress(now) * 2.).fract() * frames as f32) as u32;
            return Pose {
                row,
                frames: Some(frames),
                moving: false,
                pace: 1.,
                hold: Some(frame),
            };
        }
        let turn = cue.ball_turn(members, now);
        let left = turn.map_or_else(|| self.pet_buddy_left(), |(id, _)| self.pet_buddy_left_for(id));
        let (name, fallback) = match cue.activity {
            Some(Interaction::Share) if cue.progress(now) > 0.54 => ("eat", PetState::Waiting),
            Some(Interaction::Nuzzle) => ("crawl", PetState::Idle),
            Some(Interaction::Hug) => ("hold_companion", PetState::Idle),
            Some(Interaction::Rest) => ("yawn", PetState::Waiting),
            None if !cue.paw() => ("idle", PetState::Idle),
            _ if self.pet.move_rows.contains_key("offer_paw") => ("offer_paw", PetState::Wave),
            _ => ("crawl", PetState::Idle),
        };
        let mut pose = self.pet_pose(name, left, fallback);
        if let Some(reach) = cue.hug_reach(now)
            && let Some(frames) = pose.frames
        {
            pose.hold = Some((reach * (frames / 2) as f32).round() as u32);
        }
        if matches!(name, "crawl" | "offer_paw")
            && let Some(frames) = pose.frames
        {
            let progress = if cue.paw() {
                (cue.progress(now) * 2.).fract()
            } else {
                cue.progress(now)
            };
            let reach = (progress * 4.).min((1. - progress) * 4.).min(1.);
            let reach = if cue.activity == Some(Interaction::Play) {
                1. - turn.map_or_else(
                    || cue.solo_ball_pass(now, self.pet.buddy_surface.ball_pass()),
                    |(_, pass)| pass,
                )
            } else {
                reach
            };
            let farthest = if name == "offer_paw" {
                cue.hand.map_or(frames / 2, |(f, _, _)| f)
            } else {
                frames / 2
            };
            pose.hold = Some((reach * farthest as f32).round() as u32);
        }
        pose
    }

    pub(in super::super) fn pet_learning_routine(&self, name: &str, member: Option<&str>) -> bool {
        self.pet.world.learning.as_ref().is_some_and(|(_, run)| {
            run.id.as_deref() == Some(name) && member.is_none_or(|id| run.members.iter().any(|m| m == id))
        })
    }

    pub(in super::super) fn pet_request_missing_pose(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.pet_action_available(name)
            || self.pet_learning_routine(
                name,
                self.pet_action_needs_companion(name)
                    .then_some(self.pet.cast.current.as_str()),
            )
        {
            return;
        }
        self.pet_stop_routine();
        if self.pet_acquire_routine_drawing(name, true, cx) {
            let run = Performance {
                id: Some(name.to_owned()),
                manual: true,
                prepared: false,
                look: self.pet_look(),
                members: if self.pet_action_needs_companion(name) {
                    vec![self.pet.cast.current.clone()]
                } else {
                    vec![]
                },
                needs_companion: self.pet_action_needs_companion(name),
                rendezvous: None,
                steps: self
                    .pet_behavior(name)
                    .unwrap_or_else(|| {
                        vec![Step::Pose {
                            pose: name.to_owned(),
                            ms: 1500,
                        }]
                    })
                    .into(),
                phase: None,
            };
            self.pet.world.learning = Some((Drawing::Owner(name.to_owned()), run));
        }
        self.pet_repaint(cx);
    }

    pub(in super::super) fn pet_waits_for_drawing(&self, name: &str) -> bool {
        matches!(&self.pet.world.learning, Some((Drawing::Owner(id), _)) if id == name)
    }

    pub(in super::super) fn pet_resume_trick(&mut self) {
        let Some((asset, run)) = &self.pet.world.learning else {
            return;
        };
        if run.look != self.pet_look()
            || run.members.iter().any(|id| {
                !self
                    .pet_members()
                    .iter()
                    .any(|f| &f.id == id && f.living() && !f.sheltered)
            })
            || matches!(asset, Drawing::Companion(id, _) if self.pet.member_home(id).is_some_and(|h| h.error.is_some()))
        {
            self.pet.world.learning = None;
        } else if match asset {
            Drawing::Owner(name) => self.pet.move_rows.contains_key(name),
            Drawing::Companion(id, name) => {
                self.pet.member_home(id).is_some_and(|h| h.art.contains_key(name))
                    || self.pet_members().iter().find(|f| &f.id == id).is_some_and(|f| {
                        (name.starts_with("young-") && f.stage == crate::pet_family::Stage::Adult)
                            || name.contains("-trick-")
                                && f.lesson.is_none()
                                && matches!(
                                    f.stage,
                                    crate::pet_family::Stage::Young | crate::pet_family::Stage::Adult
                                )
                                && !f.drawings.contains(name)
                                && self.pet.household.error.is_none()
                    })
            }
        } && (!run.needs_companion || self.pet_can_coordinate())
            && !self.pet.care.asleep
            && !self.pet_game_open_now()
            && self.pet.world.performance.is_none()
            && self.pet.world.walk.is_none()
            && (!self.pet_world_active() || self.pet.world.mode == Mode::Grounded)
        {
            self.pet.world.performance = self.pet.world.learning.take().map(|(_, run)| run);
        }
    }

    pub(in super::super) fn pet_is_approaching_solo(&self, x: f32) -> bool {
        self.pet
            .world
            .performance
            .as_ref()
            .is_some_and(|run| !run.needs_companion && matches!(run.phase, Some(Phase::Travel { .. })))
            && self.pet.world.moving
            && self.pet.world.facing_left == (x < self.pet.world.body.x)
    }

    pub(in super::super) fn pet_free_for_habit(&self) -> bool {
        self.pet.world.performance.is_none()
            && self.pet.world.learning.is_none()
            && !self.pet_game_open_now()
            && (!self.pet_world_active() || self.pet.world.mode == Mode::Grounded && self.pet.world.walk.is_none())
    }

    pub(in super::super) fn has_routine(&self) -> bool {
        self.pet.world.performance.is_some()
    }

    pub(in super::super) fn pet_pane_performance(&mut self, now: Instant, cx: &mut Context<Self>) -> Option<Pose> {
        if self.settings_open {
            return None;
        }
        let run = self.pet.world.performance.take()?;
        self.pet_performance_tick(run, None, 0.08, now, cx)
    }

    pub(super) fn pet_performance_tick(
        &mut self,
        mut run: Performance,
        metrics: Option<Metrics>,
        dt: f32,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<Pose> {
        if run.look != self.pet_look()
            || self.pet.care.asleep
            || run.members.iter().any(|id| {
                !self
                    .pet_members()
                    .iter()
                    .any(|f| &f.id == id && f.living() && !f.sheltered)
            })
        {
            return None;
        }
        if !run.prepared {
            for step in &run.steps {
                let missing = step
                    .owner_drawings()
                    .into_iter()
                    .find(|name| {
                        if matches!(step, Step::Travel { .. }) {
                            !self.pet.move_rows.contains_key(*name)
                        } else {
                            self.pet_pose_frames(name).is_none()
                        }
                    })
                    .map(str::to_owned);
                if let Some(name) = missing {
                    if self.pet_acquire_routine_drawing(&name, run.manual, cx) {
                        self.pet.world.learning = Some((Drawing::Owner(name), run));
                    }
                    return None;
                }
                let mut waiting = None;
                for id in &run.members {
                    match self.with_member(id, |this| this.pet_companion_step_art(step, cx))? {
                        DrawingState::Ready => {}
                        DrawingState::Waiting(asset) => {
                            waiting = Some(Drawing::Companion(id.clone(), asset));
                            break;
                        }
                        DrawingState::Unavailable => return None,
                    }
                }
                if let Some(drawing) = waiting {
                    self.pet.world.learning = Some((drawing, run));
                    return None;
                }
            }
            run.prepared = true;
            if run.needs_companion {
                run.rendezvous = Some(now + Duration::from_secs(15));
            }
        }
        if let Some(until) = run.rendezvous {
            if self.pet_members_met(&run.members, cx) {
                run.rendezvous = None;
            } else if now < until {
                self.pet.world.performance = Some(run);
                return Some(self.pet_pose("wave", self.pet_buddy_left(), PetState::Wave));
            } else {
                self.pet_say(
                    if is_english() {
                        "I can’t reach my friend here"
                    } else {
                        "这里够不到小伙伴～"
                    }
                    .into(),
                    None,
                    BubbleKind::Info,
                );
                return None;
            }
        }
        if run.phase.is_none() {
            let step = run.steps.pop_front()?;
            let visiting = matches!(&step, Step::Desktop { desktop } if desktop == "windows");
            let Some(phase) = self.begin_step(step, run.members.first().map(String::as_str), metrics, now) else {
                self.pet_say(
                    if visiting && is_english() {
                        "I need an exposed window ledge with room above it"
                    } else if visiting {
                        "这里没有上方留得够高的窗沿～"
                    } else if is_english() {
                        "I can't do that step here yet~"
                    } else {
                        "这一步现在做不了～"
                    }
                    .into(),
                    None,
                    BubbleKind::Info,
                );
                return None;
            };
            run.phase = Some(phase);
        }
        if let Some(Phase::Physics { started, ms, .. }) = run.phase.as_mut() {
            *ms = now
                .saturating_duration_since(*started)
                .as_millis()
                .min(u32::MAX as u128) as u32;
        }
        let (pose, done) = match run.phase.as_ref()? {
            Phase::Physics { clip, ms, .. } => {
                let sample = clip.sample(*ms);
                let mut pose = if sample.owner_pose == "run" {
                    self.pet_run_pose(sample.facing_left)
                } else if let Some((row, frames)) = self.pet_pose_frames(sample.owner_pose) {
                    let row = if sample.facing_left {
                        self.pet
                            .move_rows
                            .get(&format!("{}~", sample.owner_pose))
                            .map_or(row, |r| r.0)
                    } else {
                        row
                    };
                    Pose {
                        row,
                        frames: Some(frames),
                        moving: false,
                        pace: 1.,
                        hold: None,
                    }
                } else {
                    self.pet_pose("idle", false, PetState::Idle)
                };
                if let Some(frame) = sample.owner_frame {
                    let frames = pose
                        .frames
                        .unwrap_or_else(|| self.pet.layout.frames_in_row(pose.row, None))
                        .max(1);
                    pose.hold = Some(frame.min(frames - 1));
                }
                (Some(pose), clip.finished(*ms))
            }
            Phase::Trick(lesson, owner_pose) => {
                if !self.pet_meet_companion() {
                    self.pet_rendezvous(cx);
                    self.pet.world.performance = Some(run);
                    return None;
                }
                let paired = owner_pose.as_deref().or_else(|| match lesson.trick.as_str() {
                    "wash_face" => Some("wash_face"),
                    _ => None,
                });
                let contact = Contact {
                    lesson: Some(lesson.trick.clone()),
                    owner_pose: paired.map(str::to_owned),
                    activity: None,
                    started: now,
                    hand: self.pet_low_hand(lesson.trick == "paw"),
                    length: Duration::from_millis(2 * u64::from(lesson.frames) * 210),
                };
                let pose = self.pet_contact_pose(&contact, now, &run.members);
                run.phase = Some(Phase::Contact(contact));
                (Some(pose), false)
            }
            Phase::Meet(interaction, deadline) => {
                if now >= *deadline {
                    self.pet_say(
                        if is_english() {
                            "I can’t reach my friend here"
                        } else {
                            "这里够不到小伙伴～"
                        }
                        .into(),
                        None,
                        BubbleKind::Info,
                    );
                    return None;
                }
                if self.pet_members_met(&run.members, cx) {
                    for id in &run.members {
                        if !self
                            .with_member(id, |this| this.pet_together(*interaction, cx))
                            .unwrap_or(false)
                        {
                            return None;
                        }
                    }
                    let length = match interaction {
                        Interaction::Play => (run.members.len() as u64 * 2400).max(5200),
                        Interaction::Hug => 3400,
                        Interaction::Rest => 4000,
                        Interaction::Nuzzle => 1900,
                        Interaction::Feed | Interaction::Share => 3300,
                    };
                    let contact = Contact {
                        activity: Some(*interaction),
                        lesson: None,
                        owner_pose: None,
                        started: now,
                        hand: self.pet_low_hand(false),
                        length: Duration::from_millis(length),
                    };
                    let pose = self.pet_contact_pose(&contact, now, &run.members);
                    run.phase = Some(Phase::Contact(contact));
                    (Some(pose), false)
                } else if let Some(metrics) = metrics
                    && let Some(other) = self.pet.buddy_surface.on_ledge(self.pet.world.ground)
                    && let Some((left, right, _)) = self.pet_walkable(metrics)
                {
                    let x = self.pet.world.body.x;
                    let stand = (other
                        + (x - other).signum() * (metrics.half + self.pet.size().0 * 0.12 * metrics.scale))
                        .clamp(left, right.max(left));
                    self.pet_advance(stand, dt * pet_roam::WALK_SPEED * metrics.scale, metrics, cx);
                    (Some(self.pet_run_pose(stand < x)), false)
                } else {
                    self.pet_rendezvous(cx);
                    (
                        Some(self.pet_pose("idle", self.pet.world.facing_left, PetState::Idle)),
                        false,
                    )
                }
            }
            Phase::Travel {
                pose,
                target,
                stride,
                ahead,
            } => {
                let metrics = metrics?;
                let (left, right, _) = self.pet_walkable(metrics)?;
                if right < left {
                    return None;
                }
                let x = self.pet.world.body.x;
                let to = match target {
                    Target::Cursor => {
                        let (cx0, _) = self.pet.world.cursor?;
                        x + (cx0 - x).signum() * ((cx0 - x).abs() - metrics.half).max(0.)
                    }
                    Target::LeftEdge => left,
                    Target::RightEdge => right,
                    Target::Ahead => *ahead,
                }
                .clamp(left, right);
                let to = if let Some(other) = self.pet.buddy_surface.on_ledge(self.pet.world.ground)
                    && (other - x) * (to - x) > 0.
                    && let Some(buddy) = self.pet_buddy_frame()
                {
                    let space = (2. * buddy.size * buddy.half_width + 5.) * metrics.scale;
                    if to > x {
                        to.min((right - space).max(x))
                    } else {
                        to.max((left + space).min(x))
                    }
                } else {
                    to
                };
                let facing_left = if to == x { self.pet.world.facing_left } else { to < x };
                let mut gait = if pose == "run" {
                    self.pet_run_pose(facing_left)
                } else {
                    self.pet_pose(pose, facing_left, PetState::Run)
                };
                let frames = gait
                    .frames
                    .unwrap_or_else(|| self.pet.layout.frames_in_row(gait.row, Some(PetState::Run)))
                    .max(1);
                let cycle = self.pet.layout.frame_ms(frames) as f32 * frames as f32 * gait.pace / 1000.;
                let distance = stride * 2. * metrics.half * dt / cycle;
                gait.moving = true;
                (Some(gait), self.pet_advance(to, distance, metrics, cx))
            }
            Phase::Hold { pose, until } => {
                let frame = if let Some(name) = pose {
                    let (row, frames) = self.pet_pose_frames(name)?;
                    Some(Pose {
                        row,
                        frames: Some(frames),
                        moving: false,
                        pace: 1.,
                        hold: None,
                    })
                } else {
                    None
                };
                (frame, now >= *until)
            }
            Phase::Contact(contact) => (
                Some(self.pet_contact_pose(contact, now, &run.members)),
                contact.progress(now) >= 1.,
            ),
            Phase::Desktop(expected) => match self.pet.world.walk {
                Some(walk) => (self.pet_world_walk(walk, metrics?, dt, now, cx), false),
                None if expected.is_some() && self.pet.world.ground != *expected => {
                    self.pet_say(
                        if is_english() {
                            "I missed that window ledge"
                        } else {
                            "没落到那扇窗的窗沿上～"
                        }
                        .into(),
                        None,
                        BubbleKind::Info,
                    );
                    return None;
                }
                None => (None, true),
            },
        };
        if done {
            run.phase = None;
        }
        if !done || run.steps.len() > 0 {
            self.pet.world.performance = Some(run);
        } else {
            self.pet_rest_a_while(now);
        }
        pose
    }
}
