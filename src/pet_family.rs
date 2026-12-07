//! Local household lifecycle. The gateway supplies drawings, while only time
//! spent with this device's active pet moves the household story forward.
use serde::{Deserialize, Serialize};

pub const FIRST_WISH: u64 = 30 * 60;
pub const WISH_DUE: u64 = 2 * 60 * 60;
pub const CHOICE_TIME: u64 = 10 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    #[default]
    Waiting,
    Wishing,
    Sketching,
    Choosing,
    Preparing,
    Young,
    Growing,
    Adult,
    Deferred,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Family {
    pub id: String,
    pub stage: Stage,
    pub active_secs: u64,
    pub stage_secs: u64,
    pub wish: Option<Wish>,
    pub chosen: usize,
    /// Names of validated local drawings, in completion order.
    pub drawings: Vec<String>,
    pub paid: bool,
    pub reserved: bool,
    pub lesson: Option<Lesson>,
    pub lessons: std::collections::BTreeMap<String, Lesson>,
    pub sheltered: bool,
    pub first_meeting_pending: bool,
    pub meals: u32,
    pub games: u32,
    pub rests: u32,
    pub trust_owner: u32,
    pub trust_person: u32,
    pub next_meal: u64,
    pub next_play: u64,
    pub next_rest: u64,
    pub next_pat: u64,
}

pub fn read_members<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Family>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Members(Vec<Family>),
        First(Family),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Members(all) => all,
        Stored::First(first) => vec![first],
    })
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Lesson {
    pub trick: String,
    pub drawing: String,
    pub frames: u32,
}
impl Lesson {
    pub fn asset(&self, adult: bool) -> String {
        format!("{}-trick-{}", if adult { "adult" } else { "young" }, self.trick)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Wish {
    pub name: String,
    pub species: String,
    pub reason: String,
    pub looks: [String; 2],
    pub preferred: usize,
    #[serde(default)]
    pub temperament: Temperament,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Temperament {
    Shy,
    Playful,
    #[default]
    #[serde(other)]
    Curious,
}

impl Temperament {
    pub fn warm_after(self) -> u32 {
        match self {
            Self::Shy => 5,
            Self::Curious => 3,
            Self::Playful => 2,
        }
    }
}

impl Wish {
    pub fn from_personality(personality: &str, english: bool) -> Self {
        let (species, name, reason, looks, temperament) = match personality {
            "cheerful" | "snarky" => (
                ["小雀", "finch"],
                ["啾啾", "Pip"],
                [
                    "我想养一只小雀，我走窗沿，它在旁边一蹦一蹦地陪我。",
                    "I'd love a little finch to hop along the windowsill with me.",
                ],
                [
                    "a cinnamon finch with cream cheeks",
                    "a slate-grey finch with a white bib",
                ],
                Temperament::Playful,
            ),
            "gentle" | "calm" => (
                ["小兔", "rabbit"],
                ["绒绒", "Clover"],
                [
                    "我想照顾一只小兔，等它放心了，让它靠着我打盹。",
                    "I'd like to raise a little rabbit. It could nap beside me once it feels safe.",
                ],
                [
                    "a sandy lop rabbit with a white nose",
                    "a charcoal rabbit with pale paws",
                ],
                Temperament::Shy,
            ),
            _ => (
                ["小猫", "kitten"],
                ["糯糯", "Mochi"],
                [
                    "我想养只小猫，和它一起坐在窗沿上。",
                    "I'd love to raise a kitten and sit on the windowsill together.",
                ],
                ["a silver kitten with white paws", "a ginger kitten with a cream chest"],
                Temperament::Curious,
            ),
        };
        let lang = usize::from(english);
        Self {
            species: species[lang].into(),
            name: name[lang].into(),
            reason: reason[lang].into(),
            looks: looks.map(str::to_owned),
            preferred: 0,
            temperament,
        }
    }

    pub fn valid(&self) -> bool {
        [&self.name, &self.species, &self.reason, &self.looks[0], &self.looks[1]]
            .iter()
            .all(|s| !s.trim().is_empty())
            && self.preferred < 2
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Answer {
    pub ticket: String,
    pub asset: Option<String>,
    pub error: Option<String>,
    pub choice: Option<usize>,
    pub name: Option<String>,
    pub care: Option<CareCommand>,
    pub members: Option<Vec<String>>,
    pub wish: Option<Wish>,
}

#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CareCommand {
    Hug,
    Adopt,
    Show,
    Shelter,
    Recall,
    Defer,
    Revisit,
    Choose,
    Rename,
    Feed,
    Share,
    Play,
    Rest,
    Nuzzle,
}

pub const POSES: [(&str, &str, u32); 4] = [
    ("idle", "standing quietly, breathing and blinking", 4),
    (
        "move",
        "a seamless right-facing walk or hop appropriate to the species",
        6,
    ),
    ("eat", "lowering its head and nibbling a morsel", 4),
    ("rest", "settling into a sleeping pose, quiet breathing", 4),
];

impl Family {
    pub fn enter(&mut self, stage: Stage) {
        self.reserved = false;
        self.stage = stage;
        self.stage_secs = 0;
    }

    pub fn choose(&mut self, index: usize) {
        if self.stage == Stage::Choosing && index < 2 {
            self.chosen = index;
            self.enter(Stage::Preparing);
        }
    }

    pub fn living(&self) -> bool {
        matches!(self.stage, Stage::Young | Stage::Growing | Stage::Adult)
    }

    pub fn requires_slot(&self) -> bool {
        self.lesson.as_ref().map_or(!self.paid, |lesson| {
            !self.lessons.values().any(|known| known.trick == lesson.trick)
        })
    }

    /// A reconnect may collect an issued drawing or finish an already-paid batch.
    pub fn recoverable_drawing(&self) -> Option<String> {
        if self.reserved || !self.requires_slot() {
            self.missing()
        } else {
            None
        }
    }

    pub fn drawing_lesson(&self, asset: &str) -> Option<&Lesson> {
        self.lessons
            .get(asset)
            .or_else(|| {
                self.lesson
                    .as_ref()
                    .filter(|l| l.asset(self.stage == Stage::Adult) == asset)
            })
            .or_else(|| {
                self.lessons
                    .get(&format!("young-trick-{}", asset.strip_prefix("adult-trick-")?))
            })
    }

    pub fn missing(&self) -> Option<String> {
        let prefix = match self.stage {
            Stage::Sketching => {
                return ["look-0", "look-1"]
                    .into_iter()
                    .find(|key| !self.drawings.iter().any(|done| done == key))
                    .map(str::to_owned);
            }
            Stage::Young | Stage::Adult if self.lesson.is_some() => {
                return self.lesson.as_ref().map(|l| l.asset(self.stage == Stage::Adult));
            }
            Stage::Young => "young",
            Stage::Adult => "adult",
            Stage::Preparing => "young",
            Stage::Growing if !self.drawings.iter().any(|s| s == "adult-portrait") => {
                return Some("adult-portrait".into());
            }
            Stage::Growing => "adult",
            _ => return None,
        };
        POSES
            .iter()
            .map(|(pose, ..)| format!("{prefix}-{pose}"))
            .find(|id| !self.drawings.contains(id))
            .or_else(|| {
                if self.stage != Stage::Growing {
                    return None;
                }
                self.lessons
                    .values()
                    .map(|lesson| lesson.asset(true))
                    .find(|id| !self.drawings.contains(id))
            })
    }

    pub fn reference(&self, asset: &str) -> Option<String> {
        if asset.starts_with("look-") {
            None
        } else if asset.starts_with("young-") || asset == "adult-portrait" {
            Some(format!("look-{}", self.chosen))
        } else {
            Some("adult-portrait".into())
        }
    }

    /// Returns true once when a new batch first produces usable art.
    pub fn received(&mut self, asset: &str) -> bool {
        if self.missing().as_deref() != Some(asset) {
            return false;
        }
        let charge = self.requires_slot();
        self.drawings.push(asset.into());
        self.reserved = false;
        if matches!(self.stage, Stage::Young | Stage::Adult)
            && let Some(lesson) = self.lesson.take()
        {
            self.lessons.insert(asset.to_owned(), lesson);
            return charge;
        }
        if self.stage == Stage::Growing
            && let Some(lesson) = self.drawing_lesson(asset).cloned()
        {
            self.lessons.insert(asset.to_owned(), lesson);
        }
        self.paid = true;
        if matches!(self.stage, Stage::Young | Stage::Adult) {
            return charge;
        }
        if self.missing().is_none() {
            self.first_meeting_pending |= self.stage == Stage::Preparing;
            self.enter(match self.stage {
                Stage::Sketching => Stage::Choosing,
                Stage::Preparing => Stage::Young,
                Stage::Growing => Stage::Adult,
                _ => unreachable!(),
            });
        }
        charge
    }
}
