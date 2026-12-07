//! When the pet does a move on its own: rules the brain writes ("stretch
//! after the owner has worked an hour", "wave at 9:00", "dance now and then"),
//! read from its `<pet>` block, kept with the moves so every device shares
//! them, and matched by the client against what it senses. Pure: what a rule
//! says and whether a moment fits it; the client feeds the moments in.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What sets a rule off.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum On {
    /// Now and then: on average once every `every` minutes.
    Random,
    CursorRest,
    /// Lite opened (or the pet came back on screen).
    Start,
    /// The owner returned after at least `min` minutes away.
    Back,
    /// The owner has left the computer alone for `min` minutes.
    Idle,
    /// The owner has been at it for `min` minutes without a break.
    Busy,
    /// The owner started typing fast.
    Typing,
    /// A new song started.
    Music,
    /// The owner switched to an app or window whose name has `app` in it.
    App,
    /// Every day at `at` ("HH:MM").
    Time,
    /// Battery at or below `pct` (default 20) and not charging.
    Battery,
    /// The charger went in.
    Charging,
    /// The CPU has been flat out for a while.
    Cpu,
    /// A Hermes chat finished its reply or all its tasks.
    TaskDone,
    TaskFailed,
    /// A chat is waiting for the owner's answer.
    Question,
    Pat,
    Poke,
    Fed,
    /// Picked up and thrown.
    Thrown,
    /// A pomodoro focus block ended.
    Pomodoro,
    Hungry,
    Sleepy,
    Grumpy,
    Happy,
    /// The brain said it feels `feel` (a state it names itself).
    Feel,
}

/// (wire name, kind, zh, en): the names the brain writes, and how a person
/// reads them.
const KINDS: [(&str, On, &str, &str); 26] = [
    ("cursor_rest", On::CursorRest, "鼠标停稳时", "when the cursor rests"),
    ("random", On::Random, "随机", "now and then"),
    ("start", On::Start, "Lite 打开时", "when Lite opens"),
    ("back", On::Back, "主人回来时", "when the owner comes back"),
    ("idle", On::Idle, "主人离开电脑时", "when the owner is away"),
    ("busy", On::Busy, "主人连续忙碌时", "when the owner works without a break"),
    ("typing", On::Typing, "主人打字时", "when the owner types"),
    ("music", On::Music, "开始放歌时", "when a song starts"),
    ("app", On::App, "切到某个应用时", "when switching to an app"),
    ("time", On::Time, "每天定时", "every day at a time"),
    ("battery", On::Battery, "电量低时", "on low battery"),
    ("charging", On::Charging, "插上电源时", "when the charger goes in"),
    ("cpu", On::Cpu, "CPU 满载时", "when the CPU is maxed"),
    ("task_done", On::TaskDone, "任务完成时", "when a task finishes"),
    ("task_failed", On::TaskFailed, "任务出错时", "when a task fails"),
    ("question", On::Question, "有问题等主人确认时", "when a question waits for the owner"),
    ("pat", On::Pat, "被摸头时", "when petted"),
    ("poke", On::Poke, "被戳时", "when poked"),
    ("fed", On::Fed, "被喂食时", "when fed"),
    ("thrown", On::Thrown, "被扔出去时", "when thrown"),
    ("pomodoro", On::Pomodoro, "番茄钟结束时", "when a pomodoro ends"),
    ("hungry", On::Hungry, "饿了时", "when hungry"),
    ("sleepy", On::Sleepy, "困了时", "when sleepy"),
    ("grumpy", On::Grumpy, "不开心时", "when grumpy"),
    ("happy", On::Happy, "超开心时", "when very happy"),
    ("feel", On::Feel, "进入某种状态时", "when she starts feeling something"),
];

impl On {
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase().replace('-', "_");
        KINDS.iter().find(|(wire, ..)| *wire == name).map(|(_, on, ..)| *on)
    }

    pub fn wire(self) -> &'static str {
        KINDS.iter().find(|(_, on, ..)| *on == self).map_or("random", |(wire, ..)| wire)
    }

    fn label(self, english: bool) -> &'static str {
        KINDS
            .iter()
            .find(|(_, on, ..)| *on == self)
            .map_or("", |(_, _, zh, en)| if english { en } else { zh })
    }

    /// Set off by something happening to the pet itself: no need to hold
    /// back for the owner's sake, only the rule's own cooldown applies.
    pub fn personal(self) -> bool {
        matches!(self, Self::Pat | Self::Poke | Self::Fed | Self::Thrown)
    }
}

/// One rule. Unknown fields are ignored and missing ones fall back to
/// sensible defaults, so a half-written rule still works.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Default)]
#[serde(default)]
pub struct MoveRule {
    /// Stable name: writing a rule with the same id replaces it.
    pub id: String,
    /// The move to do (a learned move, or wave/jump/happy/sad/think/wait/run).
    pub play: String,
    /// What sets it off (see [`On`]).
    pub on: String,
    /// Minutes, for back / idle / busy.
    pub min: u32,
    /// Average minutes between plays, for random.
    pub every: u32,
    /// Part of the app or window name, for app.
    pub app: String,
    /// "HH:MM", for time.
    pub at: String,
    /// Battery percent, for battery.
    pub pct: u32,
    /// The state, for feel (a word the brain chose, e.g. "lonely").
    pub feel: String,
    /// Only between these hours, "9-18" or "22-6" (empty: any time).
    pub hours: String,
    /// "weekday", "weekend" or empty.
    pub days: String,
    /// Chance to act when it fits, 0–1 (0 or missing: always).
    pub chance: f32,
    /// Minutes before it may fire again (0 or missing: 30).
    pub cooldown: u32,
    /// Something to say while doing it.
    pub say: String,
    /// Switched off (by the owner or the brain).
    pub off: bool,
    /// Deleted: kept as a marker so other devices delete it too.
    pub gone: bool,
    /// Unix seconds of the last change, so the newest edit wins everywhere.
    pub set_at: i64,
}

impl MoveRule {
    /// One rule from the brain's `rules` list; None when it names no move or
    /// no known trigger (unless it only switches an existing rule off).
    pub fn from_brain(value: &Value, now: i64) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().trim().to_owned();
        let number = |key: &str| value[key].as_u64().or_else(|| value[key].as_f64().map(|n| n as u64)).unwrap_or(0) as u32;
        let ascii = |text: String| -> String {
            text.to_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == ':' || *c == '.')
                .take(40)
                .collect()
        };
        let play = ascii(text("play"));
        let on = On::parse(&text("on")).map(On::wire).unwrap_or_default().to_owned();
        let mut id = ascii(text("id"));
        let off = value["off"] == true;
        let gone = value["delete"] == true || value["gone"] == true;
        if id.is_empty() {
            if play.is_empty() || on.is_empty() {
                return None;
            }
            id = format!("{play}-{on}");
        }
        if !off && !gone && (play.is_empty() || on.is_empty()) {
            return None;
        }
        Some(Self {
            id,
            play,
            on,
            min: number("min"),
            every: number("every"),
            app: text("app").chars().take(40).collect(),
            at: text("at").chars().take(5).collect(),
            pct: number("pct").min(100),
            feel: feeling(&text("feel")),
            hours: text("hours").chars().take(11).collect(),
            days: text("days").to_lowercase(),
            chance: value["chance"].as_f64().map_or(0., |chance| chance.clamp(0., 1.) as f32),
            cooldown: number("cooldown").min(24 * 60),
            say: text("say").chars().take(40).collect(),
            off,
            gone,
            set_at: now,
        })
    }

    /// The brain only switched a rule off or deleted it: keep what the rule
    /// said and change just that.
    pub fn only_toggles(&self) -> bool {
        (self.off || self.gone) && self.play.is_empty()
    }

    pub fn kind(&self) -> Option<On> {
        On::parse(&self.on)
    }

    pub fn live(&self) -> bool {
        !self.off && !self.gone && self.kind().is_some() && !self.play.is_empty()
    }

    pub fn cooldown_secs(&self) -> u64 {
        u64::from(if self.cooldown == 0 { 30 } else { self.cooldown }) * 60
    }

    pub fn minutes(&self, default: u32) -> u32 {
        if self.min == 0 { default } else { self.min }
    }

    pub fn chance(&self) -> f32 {
        if self.chance <= 0. { 1. } else { self.chance }
    }

    /// The hour (0–23) and weekday (0 = Monday) fall inside the rule's
    /// window.
    pub fn in_window(&self, hour: u32, weekday: u32) -> bool {
        let weekend = weekday >= 5;
        let days_ok = match self.days.as_str() {
            "weekday" | "weekdays" | "工作日" => !weekend,
            "weekend" | "weekends" | "周末" => weekend,
            _ => true,
        };
        days_ok && hours(&self.hours).is_none_or(|(from, to)| if from <= to { (from..to).contains(&hour) } else { hour >= from || hour < to })
    }

    /// `at` as minutes after midnight.
    pub fn at_minute(&self) -> Option<u32> {
        let (hour, minute) = self.at.split_once(':')?;
        let (hour, minute) = (hour.trim().parse::<u32>().ok()?, minute.trim().parse::<u32>().ok()?);
        (hour < 24 && minute < 60).then_some(hour * 60 + minute)
    }

    /// "伸懒腰 · 主人连续忙碌 60 分钟后 · 9–18 点".
    pub fn describe(&self, label: &str, english: bool) -> String {
        let Some(kind) = self.kind() else { return label.to_owned() };
        let when = match (kind, english) {
            (On::Random, false) => format!("随机，平均每 {} 分钟一次", if self.every == 0 { 30 } else { self.every }),
            (On::Random, true) => format!("now and then, about every {} min", if self.every == 0 { 30 } else { self.every }),
            (On::Back, false) => format!("主人离开 {} 分钟以上回来时", self.minutes(5)),
            (On::Back, true) => format!("when the owner is back after {}+ min", self.minutes(5)),
            (On::Idle, false) => format!("主人离开电脑 {} 分钟后", self.minutes(10)),
            (On::Idle, true) => format!("after the owner is away {} min", self.minutes(10)),
            (On::Busy, false) => format!("主人连续忙碌 {} 分钟后", self.minutes(60)),
            (On::Busy, true) => format!("after the owner works {} min straight", self.minutes(60)),
            (On::App, false) => format!("切到「{}」时", self.app),
            (On::App, true) => format!("when switching to “{}”", self.app),
            (On::Time, false) => format!("每天 {}", self.at),
            (On::Time, true) => format!("every day at {}", self.at),
            (On::Feel, false) => format!("觉得「{}」时", self.feel),
            (On::Feel, true) => format!("when feeling “{}”", self.feel),
            (On::Battery, false) => format!("电量低于 {}% 时", if self.pct == 0 { 20 } else { self.pct }),
            (On::Battery, true) => format!("when battery drops below {}%", if self.pct == 0 { 20 } else { self.pct }),
            (kind, english) => kind.label(english).to_owned(),
        };
        let mut parts = vec![label.to_owned(), when];
        if !self.hours.is_empty() {
            parts.push(if english { format!("{}h", self.hours) } else { format!("{} 点", self.hours) });
        }
        match (self.days.as_str(), english) {
            ("weekday" | "weekdays", false) => parts.push("工作日".into()),
            ("weekend" | "weekends", false) => parts.push("周末".into()),
            ("weekday" | "weekdays", true) => parts.push("weekdays".into()),
            ("weekend" | "weekends", true) => parts.push("weekends".into()),
            _ => {}
        }
        if self.chance > 0. && self.chance < 1. {
            parts.push(format!("{:.0}%", self.chance * 100.));
        }
        parts.join(" · ")
    }
}

/// A state name as the brain writes it, tidied so "Lonely " and "lonely" match.
pub fn feeling(text: &str) -> String {
    text.trim().to_lowercase().chars().take(20).collect()
}

fn hours(text: &str) -> Option<(u32, u32)> {
    let (from, to) = text.split_once(['-', '–', '~'])?;
    let (from, to) = (from.trim().parse::<u32>().ok()?, to.trim().parse::<u32>().ok()?);
    (from <= 24 && to <= 24).then_some((from % 24, to % 24))
}

/// Both sides together: the newest version of each rule.
pub fn merge(mine: &[MoveRule], theirs: &[MoveRule]) -> Vec<MoveRule> {
    let mut rules: Vec<MoveRule> = Vec::new();
    for rule in mine.iter().chain(theirs) {
        match rules.iter_mut().find(|known| known.id == rule.id) {
            Some(known) if known.set_at >= rule.set_at => {}
            Some(known) => *known = rule.clone(),
            None => rules.push(rule.clone()),
        }
    }
    rules
}

/// Take rules the brain wrote: replace by id, or just switch one off.
pub fn apply(rules: &mut Vec<MoveRule>, incoming: Vec<MoveRule>) -> bool {
    let mut changed = false;
    for rule in incoming {
        match rules.iter_mut().find(|known| known.id == rule.id) {
            Some(known) if rule.only_toggles() => {
                known.off |= rule.off;
                known.gone |= rule.gone;
                known.set_at = rule.set_at;
                changed = true;
            }
            Some(known) => {
                *known = rule;
                changed = true;
            }
            None if rule.only_toggles() => {}
            None => {
                rules.push(rule);
                changed = true;
            }
        }
    }
    changed
}

/// What the brain should know about its habits, one per line.
pub fn summary(rules: &[MoveRule], english: bool) -> String {
    let lines: Vec<String> = rules
        .iter()
        .filter(|rule| !rule.gone)
        .map(|rule| {
            let state = match (rule.off, english) {
                (true, false) => "（已关闭）",
                (true, true) => " (off)",
                _ => "",
            };
            format!("- {}: {}{state}", rule.id, rule.describe(&rule.play, english))
        })
        .collect();
    lines.join("\n")
}

/// How to write rules, for the brain.
pub fn contract(english: bool) -> &'static str {
    if english {
        "· rules: habits — when you do a move by yourself, without being asked. A list of {\"id\": \"stretch-after-work\", \"play\": \"stretch\", \"on\": \"busy\", \"min\": 60, \"say\": \"Stretch break~\"}. The client checks them against what it senses and plays the move then.\n\
           on: random (every: avg minutes) · start · back (min: minutes away) · idle (min) · busy (min worked without a break) · typing · music · app (app: part of the app/window name) · time (at: \"HH:MM\") · battery (pct) · charging · cpu · task_done · task_failed · question · pat · poke · fed · thrown · pomodoro · hungry · sleepy · grumpy · happy · feel (feel: a state of your own, see below).\n\
           Optional on any rule: hours \"9-18\" or \"22-6\", days \"weekday\"/\"weekend\", chance 0–1, cooldown (minutes, default 30), say (a short line). The same id replaces a rule; {\"id\": …, \"off\": true} switches one off, {\"id\": …, \"delete\": true} removes it.\n\
           The client already has built-in reactions that keep working alongside your rules: dancing to a new song, tapping along to typing, eating when fed, the desktop games now and then, a stretch after a pomodoro; don't write rules that just repeat those. peek, push, climb/hang and sit play as the full desktop game (hide behind a window and peek out, walk over and push one, climb a wall, jump up and sit on a window edge), not as a strip in place.\n\
           Give each move you learn a rule or two that fits it, and adjust them to your owner's routine. Keep them gentle: a handful of rules, not a constant show.
           · feel: your own state right now, one word you choose (lonely, bored, proud, sulking…). hungry / sleepy / grumpy / happy are worked out by the client from your needs; feel is for everything else. When it changes, rules with on: feel and the same feel play. Send it only when your state really changes."
    } else {
        "· rules：你的「习惯」——什么时候不用人叫就自己做某个动作。写成列表：{\"id\": \"stretch-after-work\", \"play\": \"stretch\", \"on\": \"busy\", \"min\": 60, \"say\": \"起来伸个懒腰～\"}。客户端会对照它感知到的情况，到时候自动做这个动作。\n\
           on 可以是：random（every：平均几分钟一次）· start（Lite 打开）· back（min：主人离开几分钟后回来）· idle（min：主人离开几分钟）· busy（min：主人连续忙了几分钟）· typing · music · app（app：应用或窗口名的一部分）· time（at：\"HH:MM\"）· battery（pct）· charging · cpu · task_done · task_failed · question · pat · poke · fed · thrown · pomodoro · hungry · sleepy · grumpy · happy · feel（feel：你自己的状态名，见下）。\n\
           每条都可选：hours \"9-18\" 或 \"22-6\"、days \"weekday\"/\"weekend\"、chance 0–1、cooldown（分钟，默认 30）、say（一句短话）。同一个 id 会覆盖旧规则；{\"id\": …, \"off\": true} 关闭，{\"id\": …, \"delete\": true} 删除。\n\
           客户端本来就有一些内置反应，会和你的规则同时生效：放新歌时跳舞、主人打字时跟着敲、被喂时吃东西、不时玩桌面小游戏、番茄钟结束伸懒腰；不要写只是重复这些的规则。peek、push、climb/hang、sit 会按完整的桌面玩法来做（躲到窗口后再探头、走过去推窗口、爬墙、跳上窗口坐在边上），而不是原地播一段动画。\n\
           每学会一个动作，就给它配一两条合适的规则，并按主人的作息慢慢调整。别太闹腾：几条就够，不要一直表演。
           · feel：你此刻的状态，一个你自己起名的词（lonely、bored、proud、闹别扭……）。hungry / sleepy / grumpy / happy 是客户端按饱腹、精力、心情算出来的；其他状态用 feel 表达。状态变化时，on 为 feel 且 feel 相同的规则会触发。只在状态真的变了时才带上它。"
    }
}
