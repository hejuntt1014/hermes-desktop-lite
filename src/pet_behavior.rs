//! Shared choreography. Drawing revisions belong to individual looks; behavior IDs belong to the pet.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub mod physics;

pub type Catalog = BTreeMap<String, Behavior>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Motion {
    AlongSurface {
        stride_per_cycle: f32,
        #[serde(default = "both_surfaces")]
        surfaces: Vec<Surface>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Ground,
    WindowTop,
}

fn both_surfaces() -> Vec<Surface> {
    vec![Surface::Ground, Surface::WindowTop]
}

impl Motion {
    pub fn stride_on(&self, surface: Surface) -> Option<f32> {
        let Self::AlongSurface {
            stride_per_cycle,
            surfaces,
        } = self;
        (surfaces.contains(&surface) && (0.05..=4.).contains(stride_per_cycle)).then_some(*stride_per_cycle)
    }
}

pub fn read_motion<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Motion>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(input)?).ok())
}

pub fn read_catalog<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Catalog, D::Error> {
    Ok(parse(&Value::deserialize(input)?))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Behavior {
    pub label: String,
    #[serde(default)]
    pub needs_companion: bool,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Physics {
        physics: physics::Scene,
    },
    Trick {
        #[serde(flatten)]
        lesson: crate::pet_family::Lesson,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        owner_pose: Option<String>,
    },
    Together {
        together: Interaction,
    },
    Travel {
        #[serde(rename = "move")]
        pose: String,
        to: Target,
        #[serde(default)]
        stride: Option<f32>,
    },
    Pose {
        pose: String,
        ms: u32,
    },
    Wait {
        wait_ms: u32,
    },
    Desktop {
        desktop: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Cursor,
    LeftEdge,
    RightEdge,
    Ahead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interaction {
    Hug,
    Feed,
    Share,
    Play,
    Nuzzle,
    Rest,
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Step {
    /// Artwork actually required from the owner for this step. The companion
    /// trick itself is local to the household and is resolved separately.
    pub fn owner_drawings(&self) -> Vec<&str> {
        if let Self::Physics { physics } = self {
            return physics
                .beats
                .iter()
                .filter_map(|b| b.owner_pose.as_deref())
                .filter(|p| !matches!(*p, "idle" | "run"))
                .collect();
        }
        let first = match self {
            Self::Travel { pose, .. } if pose == "run" => None,
            Self::Travel { pose, .. } | Self::Pose { pose, .. } => Some(pose.as_str()),
            Self::Trick { lesson, owner_pose } => owner_pose.as_deref().or(match lesson.trick.as_str() {
                "paw" => Some("offer_paw"),
                "wash_face" => Some("wash_face"),
                _ => None,
            }),
            Self::Together { together } => Some(match together {
                Interaction::Feed | Interaction::Play | Interaction::Share => "offer_paw",
                Interaction::Hug => "hold_companion",
                Interaction::Nuzzle => "crawl",
                Interaction::Rest => "yawn",
            }),
            _ => None,
        };
        [
            first,
            matches!(
                self,
                Self::Together {
                    together: Interaction::Share
                }
            )
            .then_some("eat"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn needs_desktop(&self) -> bool {
        matches!(self, Self::Travel { .. } | Self::Desktop { .. })
    }

    fn valid(&self) -> bool {
        match self {
            Self::Physics { physics } => physics.valid(),
            Self::Travel { pose, stride, .. } => {
                identifier(pose) && stride.is_none_or(|value| (0.05..=4.).contains(&value))
            }
            Self::Pose { pose, ms } => identifier(pose) && (1..=30_000).contains(ms),
            Self::Together { .. } => true,
            Self::Trick { lesson, owner_pose } => {
                identifier(&lesson.trick)
                    && !lesson.drawing.trim().is_empty()
                    && (2..=8).contains(&lesson.frames)
                    && owner_pose.as_deref().is_none_or(identifier)
            }
            Self::Wait { wait_ms } => (1..=30_000).contains(wait_ms),
            Self::Desktop { desktop } => matches!(
                desktop.as_str(),
                "climb" | "hang" | "windows" | "sit" | "peek" | "push" | "chase" | "taskbar"
            ),
        }
    }
}

fn parse(value: &Value) -> Catalog {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, value)| {
            let behavior: Behavior = serde_json::from_value(value.clone()).ok()?;
            if !identifier(id)
                || behavior.label.trim().is_empty()
                || behavior.steps.len() > 16
                || !behavior.steps.iter().all(Step::valid)
            {
                return None;
            }
            Some((id.clone(), behavior))
        })
        .collect()
}

pub fn bundled() -> &'static Catalog {
    static ROUTINES: std::sync::LazyLock<Catalog> = std::sync::LazyLock::new(|| {
        parse(&serde_json::from_str(include_str!("../assets/pet/paired-routines.json")).expect("bundled routine JSON"))
    });
    &ROUTINES
}

pub fn from_reply(value: &Value, now: i64) -> Catalog {
    let mut entries = parse(value);
    for entry in entries.values_mut() {
        entry.updated_at = now;
    }
    entries
}

pub fn merge(into: &mut Catalog, incoming: &Catalog) -> bool {
    let mut changed = false;
    for (id, behavior) in incoming {
        if into.get(id).is_none_or(|old| old.updated_at < behavior.updated_at) {
            into.insert(id.clone(), behavior.clone());
            changed = true;
        }
    }
    changed
}

pub fn contract(english: bool) -> &'static str {
    if english {
        r#"
· behaviors: reusable desktop routines keyed by ID. Example {"behaviors":{"sneak":{"label":"Sneak over","steps":[{"move":"tiptoe","to":"cursor","stride":0.45},{"wait_ms":350},{"pose":"wave","ms":900}]}},"emote":"sneak"}. Use learned poses or run for travel. Targets: cursor, ahead, left_edge, right_edge on the current surface. Stride is body widths per cycle. A {"desktop":"climb"} step uses an enabled desktop activity (climb/windows/peek/push/chase/taskbar). For your own companion, reply with companion:{ticket:<the selected local member ID>,care:<shelter/recall/defer/revisit/choose/rename/feed/share/play/rest/nuzzle/hug>}; choice 0 or 1 when the owner picks a sketch; name for rename. Keep steps short (up to 16). Use the same ID to update, empty steps to forget, rules.play to schedule, on:cursor_rest when the mouse stops. Reuse drawings across routines and looks. A move requiring your companion animal sets "needs_companion":true. Use {"together":"nuzzle"} (or feed/play/rest) for meeting it; {"together":"hug"} invites the selected animal to hop into your arms. Solo poses can also be used on their own. A step {"trick":"paw","drawing":"offer a front paw","frames":4} teaches and plays a trick on the companion's own body. In that same step, owner_pose can name the owner's simultaneous gesture. Draw the named owner gesture for the current look. When teaching a new paired drawing, return a behavior under the same ID defining the partner response with together or trick; needs_companion gates presence. For authored two-body movement use a step {"physics":{"beats":[{"actor":"companion","ms":500,"motion":{"op":"attach","at":"shoulder"},"companion_pose":"move"},{"actor":"owner","ms":900,"motion":{"op":"place","offset":[0.4,0]},"owner_pose":"run"},{"actor":"companion","ms":600,"motion":{"op":"release"},"arc":0.3}]}}. Read pet-evolution for contact points, pose tracks and offsets. Use the household report for adoption tickets, visibility and group play. Use emote to start a listed routine or rules.play for a conditional habit."#
    } else {
        r#"
· behaviors 是跨造型共享的桌面玩法，按短英文 ID 保存。例如 {"behaviors":{"sneak":{"label":"悄悄靠近","steps":[{"move":"tiptoe","to":"cursor","stride":0.45},{"wait_ms":350},{"pose":"wave","ms":900}]}},"emote":"sneak"}。移动可用学过的姿势或 run，目的地选当前地面或窗沿上的 cursor、ahead、left_edge、right_edge。stride 是每轮前进几个身宽。{"desktop":"climb"} 可调用已开启的 climb/windows/peek/push/chase/taskbar 桌面玩法。照顾本机的小伙伴用 companion 字段：ticket 填所选小伙伴的本机成员 ID，care 选 shelter（回窝）、recall（叫回来）、defer（先别养）、revisit、choose、rename、feed、share、play、rest、nuzzle、hug；选小像可带 choice 0 或 1，改名时用 name 填新名字。最多 16 步，同 ID 更新，空 steps 遗忘。习惯的 play 可引用玩法 ID，on:cursor_rest 表示鼠标停稳。复用已有姿势，无需重新画。专门跟你养的小伙伴互动的姿势或玩法要写 "needs_companion":true，也可以编排 {"together":"nuzzle"}（或 feed/play/rest），碰面后再互动。{"together":"hug"} 会邀请选中的小伙伴跳到手上。普通挥手等姿势单独也能做。小伙伴自己的新动作使用步骤 {"trick":"paw","drawing":"伸出一只前爪碰手","frames":4}，它会照本机动物当前的样子学。同一步的 owner_pose 可指定主宠同时做的姿势，请为当前造型画好该姿势。若新画的主宠动作需要小伙伴回应，用同 ID 的 behavior 把小伙伴的 together 或 trick 步骤一起返回；needs_companion 只控制在场条件。双人位移可以在步骤里编 {"physics":{"beats":[{"actor":"companion","ms":500,"motion":{"op":"attach","at":"shoulder"},"companion_pose":"move"},{"actor":"owner","ms":900,"motion":{"op":"place","offset":[0.4,0]},"owner_pose":"run"},{"actor":"companion","ms":600,"motion":{"op":"release"},"arc":0.3}]}}。touch 到达接触点，attach 贴住并随对方移动，hold 停留，release 回到起点。用 pet-evolution 查看身体锚点、自定义坐标和双角色姿势。再次领养、选择出场成员和集体玩耍按本机家庭名单里的协议执行。用 emote 发起列出的组合，用 rules.play 安排条件触发。"#
    }
}
