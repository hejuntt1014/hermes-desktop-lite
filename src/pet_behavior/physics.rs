//! Authored kinematic choreography. Coordinates in the solver are logical pixels,
//! relative to the owner's resting feet, with positive y pointing down.
use super::identifier;
use crate::pet_family::Lesson;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Owner,
    Companion,
}
impl Actor {
    fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::Companion => 1,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Landmark {
    #[default]
    Feet,
    Belly,
    Back,
    Hand,
    Elbow,
    Shoulder,
    Head,
}
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Anchor {
    Named(Landmark),
    Point([f32; 2]),
}
impl Default for Anchor {
    fn default() -> Self {
        Self::Named(Landmark::Feet)
    }
}
impl Anchor {
    fn xy(self) -> [f32; 2] {
        match self {
            Self::Point(p) => p,
            Self::Named(a) => match a {
                Landmark::Feet => [0., 0.],
                Landmark::Belly => [0., 0.38],
                Landmark::Back => [-0.70, 0.48],
                Landmark::Hand => [0.90, 0.18],
                Landmark::Elbow => [0.65, 0.33],
                Landmark::Shoulder => [0.66, 0.49],
                Landmark::Head => [0., 0.95],
            },
        }
    }
    fn valid(self) -> bool {
        self.xy().iter().all(|x| (-1.5..=1.5).contains(x))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Motion {
    /// Touch an anchor on the other actor, or keep following it after arrival.
    Touch {
        at: Anchor,
        #[serde(default)]
        contact: Anchor,
    },
    Attach {
        at: Anchor,
        #[serde(default)]
        contact: Anchor,
    },
    /// Offset from this actor's own start, in its painted heights (forward, up).
    Place {
        offset: [f32; 2],
    },
    Hold,
    Release,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum BuddyPose {
    Basic(String),
    Trick(Lesson),
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Beat {
    pub actor: Actor,
    pub ms: u32,
    pub motion: Motion,
    /// Peak arc above a straight segment, in the moving actor's heights.
    #[serde(default)]
    pub arc: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_pose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_frame: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub companion_pose: Option<BuddyPose>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub beats: Vec<Beat>,
}

impl Scene {
    pub fn valid(&self) -> bool {
        if self.beats.is_empty() || self.beats.len() > 32 {
            return false;
        }
        let mut pinned = [false; 2];
        let mut total = 0;
        for beat in &self.beats {
            if !(1..=30_000).contains(&beat.ms)
                || !(0.0..=1.5).contains(&beat.arc)
                || !beat.owner_pose.as_deref().is_none_or(|p| p == "idle" || identifier(p))
                || !beat.owner_frame.is_none_or(|f| f < 32)
                || !beat.companion_pose.as_ref().is_none_or(|p| match p {
                    BuddyPose::Basic(p) => matches!(p.as_str(), "idle" | "move" | "eat" | "rest"),
                    BuddyPose::Trick(l) => {
                        identifier(&l.trick) && !l.drawing.trim().is_empty() && (2..=8).contains(&l.frames)
                    }
                })
            {
                return false;
            }
            total += beat.ms;
            let i = beat.actor.index();
            match beat.motion {
                Motion::Attach { at, contact } | Motion::Touch { at, contact } => {
                    if pinned[1 - i] || !at.valid() || !contact.valid() {
                        return false;
                    }
                    pinned[i] = matches!(beat.motion, Motion::Attach { .. });
                }
                Motion::Place { offset } => {
                    if !offset.iter().all(|n| (-2.0..=2.0).contains(n)) {
                        return false;
                    }
                    pinned[i] = false;
                }
                Motion::Release => pinned[i] = false,
                Motion::Hold => {
                    if beat.arc != 0. {
                        return false;
                    }
                }
            }
        }
        total <= 120_000
    }
}

pub type Position = [f32; 2];
#[derive(Clone, Copy)]
pub struct Rig {
    pub half: f32,
    pub height: f32,
}
impl Rig {
    fn anchor(self, anchor: Anchor, side: f32) -> Position {
        let [x, y] = anchor.xy();
        [side * x * self.half, -y * self.height]
    }
}
#[derive(Clone, Copy)]
struct Link {
    at: Anchor,
    contact: Anchor,
}
struct Segment {
    beat: Beat,
    from: [Position; 2],
    to: [Position; 2],
    follower: bool,
    start: u32,
    companion_pose_start: u32,
    owner_pose: String,
    owner_frame: Option<u32>,
    companion_pose: BuddyPose,
}

pub struct Stage {
    pub home: Position,
    pub rigs: [Rig; 2],
    pub bounds: Option<[f32; 4]>,
}
/// Each segment is compiled once from the preceding endpoint. An attached
/// follower inherits the host's displacement, including its arc, on every tick.
pub struct Clip {
    bounds: Option<[f32; 4]>,
    segments: Vec<Segment>,
    home: [Position; 2],
    rigs: [Rig; 2],
    duration: u32,
    settle: u32,
}
#[derive(Clone, Copy)]
pub struct Sample<'a> {
    pub owner: Position,
    pub companion: Position,
    pub owner_pose: &'a str,
    pub facing_left: bool,
    pub owner_frame: Option<u32>,
    pub companion_pose: &'a BuddyPose,
    pub elapsed: u32,
}
fn mix(from: Position, to: Position, t: f32) -> Position {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t)
}
impl Clip {
    pub fn new(scene: Scene, stage: Stage) -> Self {
        let Stage {
            home: companion_home,
            rigs,
            mut bounds,
        } = stage;
        let home = [[0., 0.], companion_home];
        let mut position = home;
        let mut links: [Option<Link>; 2] = [None, None];
        let side = if companion_home[0] < 0. { -1. } else { 1. };
        let mut owner_pose = "idle".to_owned();
        let mut owner_frame = None;
        let mut companion_pose = BuddyPose::Basic("idle".into());
        let mut companion_pose_start = 0;
        let mut segments = Vec::with_capacity(scene.beats.len());
        let mut duration = 0;
        for beat in scene.beats {
            let i = beat.actor.index();
            let j = 1 - i;
            let facing = if i == 0 { side } else { -side };
            if let Some(p) = &beat.owner_pose {
                owner_pose = p.clone();
                owner_frame = None;
            }
            if beat.owner_frame.is_some() {
                owner_frame = beat.owner_frame;
            }
            if let Some(p) = &beat.companion_pose
                && p != &companion_pose
            {
                companion_pose_start = duration;
                companion_pose = p.clone();
            }
            let from = position;
            match beat.motion {
                Motion::Attach { at, contact } | Motion::Touch { at, contact } => {
                    let dest = rigs[j].anchor(at, -facing);
                    let own = rigs[i].anchor(contact, facing);
                    position[i] = std::array::from_fn(|k| position[j][k] + dest[k] - own[k]);
                    links[i] = matches!(beat.motion, Motion::Attach { .. }).then_some(Link { at, contact });
                }
                Motion::Place { offset } => {
                    position[i] = [
                        home[i][0] + offset[0] * facing * rigs[i].height,
                        home[i][1] - offset[1] * rigs[i].height,
                    ];
                    links[i] = None;
                }
                Motion::Release => {
                    position[i] = home[i];
                    links[i] = None;
                }
                Motion::Hold => {}
            }
            if let Some(link) = links[j] {
                let host = rigs[i].anchor(link.at, facing);
                let own = rigs[j].anchor(link.contact, -facing);
                position[j] = std::array::from_fn(|k| position[i][k] + host[k] - own[k]);
            }
            let start = duration;
            duration += beat.ms;
            segments.push(Segment {
                beat,
                from,
                to: position,
                follower: links[j].is_some(),
                start,
                owner_pose: owner_pose.clone(),
                owner_frame,
                companion_pose: companion_pose.clone(),
                companion_pose_start,
            });
        }
        let settle = if position != home { 420 } else { 0 };
        // Avoid snapping an actor that was already partially outside the viewport.
        if let Some(b) = &mut bounds {
            for (p, r) in home.iter().zip(rigs) {
                b[0] = b[0].min(p[0] - r.half);
                b[1] = b[1].min(p[1] - r.height);
                b[2] = b[2].max(p[0] + r.half);
                b[3] = b[3].max(p[1]);
            }
        }
        Self {
            segments,
            home,
            rigs,
            duration,
            settle,
            bounds,
        }
    }
    pub fn finished(&self, ms: u32) -> bool {
        ms >= self.duration + self.settle
    }
    pub fn sample(&self, ms: u32) -> Sample<'_> {
        let index = self.segments.partition_point(|s| s.start <= ms).saturating_sub(1);
        let s = &self.segments[index];
        let dt = ms.saturating_sub(s.start);
        let mut pos: [Position; 2];
        if ms >= self.duration {
            let t = if self.settle == 0 {
                1.
            } else {
                ((ms - self.duration) as f32 / self.settle as f32).min(1.)
            };
            pos = std::array::from_fn(|i| mix(s.to[i], self.home[i], t * t * (3. - 2. * t)));
        } else {
            let t = dt as f32 / s.beat.ms as f32;
            pos = std::array::from_fn(|i| mix(s.from[i], s.to[i], t * t * (3. - 2. * t)));
            let i = s.beat.actor.index();
            let arc = 4. * t * (1. - t) * s.beat.arc * self.rigs[i].height;
            pos[i][1] -= arc;
            if s.follower {
                pos[1 - i][1] -= arc;
            }
        }
        if let Some([l, t, r, b]) = self.bounds {
            // Translate the pair together so a pinned contact survives at an edge.
            let margin = |low: f32, high: f32| {
                if low <= high {
                    0f32.clamp(low, high)
                } else {
                    (low + high) * 0.5
                }
            };
            let [a, c] = pos;
            let [ra, rc] = self.rigs;
            let dx = margin(
                l - (a[0] - ra.half).min(c[0] - rc.half),
                r - (a[0] + ra.half).max(c[0] + rc.half),
            );
            let dy = margin(t - (a[1] - ra.height).min(c[1] - rc.height), b - a[1].max(c[1]));
            for point in &mut pos {
                point[0] += dx;
                point[1] += dy;
            }
        }
        Sample {
            owner: pos[0],
            companion: pos[1],
            facing_left: self.home[1][0] < 0.,
            owner_pose: &s.owner_pose,
            owner_frame: s.owner_frame,
            companion_pose: &s.companion_pose,
            elapsed: ms - s.companion_pose_start,
        }
    }
}
