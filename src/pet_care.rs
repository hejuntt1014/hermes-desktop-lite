//! Looking after the pet: needs that drift on a slow clock, snacks earned
//! from finished work, feeding, petting (rub its head), poking, falling
//! asleep when the owner is away at night, and short emotes (built-in poses
//! or moves it learned). Rules live in `pet_life`; this is the glue.

use crate::i18n::text as tr;

use std::time::{Duration, Instant};

use gpui::{Context, Point, Window};

use crate::{
    i18n::is_english,
    pet::PetState,
    pet_life::{Fed, Feeling, Poked, Treat},
    pet_roam::Rng,
    pet_senses,
};

use super::{Desktop, pet_controller::{Beat, BubbleKind}};

const VITALS_EVERY: Duration = Duration::from_secs(20);
const SAVE_EVERY: Duration = Duration::from_secs(120);
const NAG_EVERY: Duration = Duration::from_secs(40 * 60);
/// Head rubs: a direction change of at least this many pixels counts.
const RUB_TRAVEL: f32 = 6.;
const RUB_WINDOW: Duration = Duration::from_millis(1400);
const FLAIR: Duration = Duration::from_millis(1300);
const EMOTE_LOOPS: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FlairKind {
    Heart,
    Snack(crate::pet_life::Treat),
    Angry,
}

#[derive(Clone, Copy)]
pub(super) struct Flair {
    pub kind: FlairKind,
    pub until: Instant,
    pub seq: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Emote {
    pub row: usize,
    pub frames: u32,
    pub started: Instant,
    pub loops: u32,
    pub needs_companion: bool,
}

#[derive(Default)]
struct Rub {
    last_x: Option<f32>,
    /// +1 / -1: the way the pointer last travelled.
    dir: f32,
    /// Where the current direction began.
    turn_x: f32,
    reversals: u32,
    since: Option<Instant>,
}

pub(super) struct PendingPerformance {
    pub partner:Option<String>,
    pub action: String,
    pub look: String,
    pub drawings: Vec<String>,
    pub until: Instant,
}

#[derive(Default)]
pub(super) struct Care {
    pub asleep: bool,
    asleep_since: Option<Instant>,
    vitals_at: Option<Instant>,
    saved_at: Option<Instant>,
    nagged_at: Option<Instant>,
    feeling: Option<Feeling>,
    rub: Rub,
    pub emote: Option<Emote>,
    /// A learned move to show off once its frames arrive.
    pub queued_emote: Option<PendingPerformance>,
    pub flair: Option<Flair>,
    flairs: usize,
    rng: Rng,
}

fn pick<'a>(rng: &mut Rng, zh: &[&'a str], en: &[&'a str]) -> &'a str {
    let lines = if is_english() { en } else { zh };
    lines[(rng.next() * lines.len() as f64) as usize % lines.len()]
}

fn night() -> bool {
    use chrono::Timelike;
    chrono::Local::now().hour() < 7
}

impl Desktop {
    fn pet_flair(&mut self, kind: FlairKind) {
        let care = &mut self.pet.care;
        care.flairs += 1;
        care.flair = Some(Flair {
            kind,
            until: Instant::now() + FLAIR,
            seq: care.flairs,
        });
    }

    /// Slow bookkeeping on the animation clock: needs, sleep, nags.
    pub(super) fn pet_care_tick(&mut self, state: PetState, now: Instant, cx: &mut Context<Self>) {
        self.pet_ask_sync(cx);
        if self.pet.care.flair.is_some_and(|flair| flair.until <= now) {
            self.pet.care.flair = None;
        }
        if let Some(emote) = self.pet.care.emote {
            let frame_ms = Duration::from_millis(self.pet.layout.frame_ms(emote.frames));
            if emote.needs_companion && !self.pet_companion_present() || now.duration_since(emote.started) >= frame_ms * emote.frames * emote.loops {
                self.pet.care.emote = None;
            }
        }
        if let Some(pending) = self.pet.care.queued_emote.take() {
            if now < pending.until && pending.partner.as_ref().is_none_or(|id| self.visible_members().contains(id)) && self.pet_action_available(&pending.action) && pending.look == self.pet_look()
                && !(pending.drawings.iter().all(|id| self.pet.move_rows.contains_key(id))
                    && match &pending.partner {Some(id)=>self.with_member(id,|this|this.pet_request_action(&pending.action)).unwrap_or(false),None=>self.pet_request_action(&pending.action)})
            {
                self.pet.care.queued_emote = Some(pending);
            }
        }
        if self.pet.care.vitals_at.is_some_and(|at| now.duration_since(at) < VITALS_EVERY) {
            return;
        }
        self.pet.care.vitals_at = Some(now);
        if self.settings.display.pet.souls.get(&self.pet_slug()).is_none_or(|soul| soul.persona.is_none()) {
            return;
        }
        let idle = pet_senses::idle_secs();
        let working = state != PetState::Idle;
        let energy = self.pet_soul().vitals.energy;
        let was_asleep = self.pet.care.asleep;
        let asleep = if was_asleep {
            // Stay asleep until the owner is back (or there's work to watch).
            !working && (idle >= 3 || energy < 6.) && !self.pet.view.actions
        } else {
            !working && ((idle >= 240 && (night() || energy < 30.)) || energy < 6.)
        };
        self.pet.care.asleep = asleep;
        if asleep && !was_asleep {
            self.pet.care.asleep_since = Some(now);
            self.pet.bubble = None;
        } else if !asleep && was_asleep {
            let slept = self.pet.care.asleep_since.take().map_or(Duration::ZERO, |since| now.duration_since(since));
            if slept >= Duration::from_secs(20 * 60) {
                let line = pick(&mut self.pet.care.rng, &["睡醒啦～", "呼……睡得好香", "主人回来啦！"], &["Morning~", "Mm, good nap", "You're back!"]);
                self.pet_say(line.to_owned(), None, BubbleKind::Info);
                self.pet_beat(Beat::Wake);
            }
        }
        let unix = chrono::Utc::now().timestamp();
        let vitals = &mut self.pet_soul().vitals;
        if vitals.updated_at == 0 {
            vitals.updated_at = unix;
        }
        vitals.advance(unix, asleep);
        let feeling = vitals.feeling();
        let changed = self.pet.care.feeling.replace(feeling).is_some_and(|before| before != feeling);
        if changed {
            let note = match feeling {
                Feeling::Hungry => Some(tr("你开始觉得饿了")),
                Feeling::Sleepy => Some(tr("你困得不行了")),
                Feeling::Grumpy => Some(tr("你有点闷闷不乐")),
                Feeling::Happy => Some(tr("你现在超开心")),
                Feeling::Content => None,
            };
            if let Some(note) = note {
                self.pet_brain_note(note.to_owned(), false);
            }
            let habit = match feeling {
                Feeling::Hungry => Some(crate::pet_rules::On::Hungry),
                Feeling::Sleepy => Some(crate::pet_rules::On::Sleepy),
                Feeling::Grumpy => Some(crate::pet_rules::On::Grumpy),
                Feeling::Happy => Some(crate::pet_rules::On::Happy),
                Feeling::Content => None,
            };
            if let Some(habit) = habit {
                self.pet_habit(habit);
            }
        }
        let quiet = self.pet.bubble.is_some() || asleep || working;
        if !quiet
            && matches!(feeling, Feeling::Hungry)
            && self.pet.care.nagged_at.is_none_or(|at| now.duration_since(at) >= NAG_EVERY)
        {
            self.pet.care.nagged_at = Some(now);
            let line = pick(
                &mut self.pet.care.rng,
                &["肚子咕咕叫了……", "想吃小鱼干……", "有没有吃的呀？"],
                &["My tummy's rumbling…", "Snack time?", "Anything to eat?"],
            );
            self.pet_say(line.to_owned(), None, BubbleKind::Info);
        }
        if self.pet.care.saved_at.is_none_or(|at| now.duration_since(at) >= SAVE_EVERY) {
            self.pet.care.saved_at = Some(now);
            self.schedule_save(cx);
        }
    }

    /// Finished work drops treats for the pet, a random kind each.
    pub(super) fn pet_earn_snacks(&mut self, snacks: u32) {
        if self.settings.display.pet.souls.get(&self.pet_slug()).is_none_or(|soul| soul.persona.is_none()) {
            return;
        }
        for _ in 0..snacks {
            let treat = Treat::roll(self.pet.care.rng.next());
            if self.pet_soul().vitals.earn(treat) {
                self.pet_flair(FlairKind::Snack(treat));
            }
        }
    }

    /// Being petted or playing now and then turns up a treat (a few a day).
    pub(super) fn pet_maybe_find(&mut self, chance: f64) {
        if self.settings.display.pet.souls.get(&self.pet_slug()).is_none_or(|soul| soul.persona.is_none()) {
            return;
        }
        if self.pet.care.rng.next() >= chance || !self.pet_soul().vitals.may_find(chrono::Utc::now().timestamp()) {
            return;
        }
        let treat = Treat::roll(self.pet.care.rng.next());
        if !self.pet_soul().vitals.earn(treat) {
            return;
        }
        self.pet_flair(FlairKind::Snack(treat));
        let (zh, en) = treat.name();
        let emoji = treat.emoji();
        let line = if is_english() { format!("Look, I found a {en}! {emoji}") } else { format!("咦，捡到一个{zh}！{emoji}") };
        self.pet_say(line, None, BubbleKind::Info);
    }

    pub(super) fn pet_feed(&mut self, cx: &mut Context<Self>) {
        self.pet_wake_up();
        let fed = self.pet_soul().vitals.feed();
        let rng = &mut self.pet.care.rng;
        let line = match fed {
            Fed::Ate(treat) => {
                let (zh, en) = treat.name();
                let emoji = treat.emoji();
                let (zh_lines, en_lines): ([String; 3], [String; 3]) = (
                    [format!("{emoji} {zh}！好吃～谢谢主人"), format!("啊呜——{zh}好香！"), format!("最喜欢{zh}了！{emoji}")],
                    [format!("{emoji} {en}! Yum, thank you~"), format!("Nom nom, {en}!"), format!("I love {en}! {emoji}")],
                );
                let index = (rng.next() * 3.) as usize % 3;
                if is_english() { en_lines[index].clone() } else { zh_lines[index].clone() }
            }
            Fed::Full => pick(rng, &["吃不下啦……", "肚子圆滚滚的～"], &["I'm stuffed…", "So full~"]).to_owned(),
            Fed::NoSnacks => pick(
                rng,
                &["零食吃完啦，完成任务、陪我玩都可能掉落哦", "没有零食了……多让我干点活吧！"],
                &["Out of treats — tasks and playtime drop more", "No treats left… give me some work!"],
            )
            .to_owned(),
        };
        self.pet_say(line, None, BubbleKind::Info);
        if let Fed::Ate(treat) = fed {
            self.pet_beat(Beat::Celebrate);
            self.pet_flair(FlairKind::Heart);
            self.pet_want_pose("eat");
            let note = if is_english() { format!("Your owner fed you a {}", treat.name().1) } else { format!("主人喂你吃了一个{}", treat.name().0) };
            self.pet_brain_note(note, false);
            self.pet_habit(crate::pet_rules::On::Fed);
        }
        self.schedule_save(cx);
    }

    /// A click on the pet that isn't about anything in particular.
    pub(super) fn pet_poke(&mut self, cx: &mut Context<Self>) {
        if self.pet.care.asleep {
            self.pet_wake_up();
            let line = pick(&mut self.pet.care.rng, &["唔……？", "被吵醒了……", "嗯？我没睡！"], &["Hm…?", "You woke me…", "I wasn't sleeping!"]);
            self.pet_say(line.to_owned(), None, BubbleKind::Info);
            return;
        }
        let poked = self.pet_soul().vitals.poke(chrono::Utc::now().timestamp());
        let rng = &mut self.pet.care.rng;
        let line = match poked {
            Poked::Giggle => pick(rng, &["嘿嘿～", "干嘛戳我～", "痒！", "在呢在呢"], &["Hehe~", "Hey, that tickles!", "Yes?", "I'm here~"]),
            Poked::Annoyed => pick(rng, &["别戳啦！", "哼，不理你了", "再戳我就生气了！"], &["Stop poking!", "Hmph!", "I'll get mad!"]),
        };
        self.pet_say(line.to_owned(), None, BubbleKind::Info);
        if poked == Poked::Annoyed {
            self.pet_beat(Beat::Failed);
            self.pet_flair(FlairKind::Angry);
        } else {
            if !self.pet_habit(crate::pet_rules::On::Poke) {
                self.pet_play_emote("wave");
            }
            self.pet_maybe_find(0.03);
        }
        self.schedule_save(cx);
    }

    pub(super) fn pet_wake_up(&mut self) {
        if self.pet.care.asleep {
            self.pet.care.asleep = false;
            self.pet.care.asleep_since = None;
            self.pet.care.vitals_at = Some(Instant::now());
        }
    }

    /// Track the pointer rubbing back and forth over the pet's head.
    /// `local` is the pointer inside the sprite, if it is over the head.
    pub(super) fn pet_track_rub(&mut self, head: Option<Point<f32>>, now: Instant, cx: &mut Context<Self>) {
        let rub = &mut self.pet.care.rub;
        let Some(head) = head else {
            *rub = Rub::default();
            return;
        };
        if rub.since.is_some_and(|since| now.duration_since(since) > RUB_WINDOW) {
            rub.reversals = 0;
            rub.since = None;
        }
        let Some(last) = rub.last_x.replace(head.x) else {
            rub.turn_x = head.x;
            return;
        };
        let delta = head.x - last;
        if delta.abs() < 0.5 {
            return;
        }
        let dir = delta.signum();
        if dir != rub.dir {
            if (last - rub.turn_x).abs() >= RUB_TRAVEL && rub.dir != 0. {
                rub.reversals += 1;
                rub.since.get_or_insert(now);
            }
            rub.dir = dir;
            rub.turn_x = last;
        }
        if rub.reversals < 3 {
            return;
        }
        rub.reversals = 0;
        rub.since = None;
        self.pet_wake_up();
        let counted = self.pet_soul().vitals.pat(chrono::Utc::now().timestamp());
        self.pet_flair(FlairKind::Heart);
        if counted {
            self.pet_maybe_find(0.08);
        }
        if counted && self.pet.bubble.is_none() {
            let line = pick(&mut self.pet.care.rng, &["嘿嘿～好舒服", "再摸摸～", "喵呜～", "最喜欢主人了"], &["Hehe~ that's nice", "More pats~", "Purr~", "Love you~"]);
            self.pet_say(line.to_owned(), None, BubbleKind::Info);
            self.pet_beat(Beat::Celebrate);
            self.pet_brain_note(tr("主人摸了摸你的头").to_owned(), false);
            self.pet_habit(crate::pet_rules::On::Pat);
        }
        self.schedule_save(cx);
    }

    /// Play a named move: a built-in pose or one the pet learned.
    pub(super) fn pet_pose_frames(&self, name: &str) -> Option<(usize, u32)> {
        if let Some(frames) = self.pet.move_rows.get(name) {
            return Some(*frames);
        }
        let state = match name {
            "wave" | "waving" | "hi" | "hello" | "greet" => Some(PetState::Wave),
            "jump" | "happy" | "celebrate" | "excited" | "yay" => Some(PetState::Jump),
            "sad" | "cry" | "failed" | "upset" | "angry" => Some(PetState::Failed),
            "think" | "thinking" | "review" | "read" | "curious" => Some(PetState::Review),
            "wait" | "waiting" | "bored" | "sleepy" => Some(PetState::Waiting),
            "run" | "running" => Some(PetState::Run),
            _ => None,
        };
        let state = state?;
        let row = self.pet.layout.state_row(state);
        (row != self.pet.layout.state_row(PetState::Idle)).then(|| (row, self.pet.layout.frames_in_row(row, Some(state))))
    }

    pub(super) fn pet_play_emote(&mut self, name: &str) {
        if !self.pet_action_available(name) { return; }
        let Some((row, frames)) = self.pet_pose_frames(name) else { return };
        self.pet_wake_up();
        self.pet.care.emote = Some(Emote {
            row,
            frames: frames.max(1),
            started: Instant::now(),
            loops: EMOTE_LOOPS,
            needs_companion: self.pet_action_needs_companion(name),
        });
    }

    /// The emote frame to draw now, if one is playing.
    pub(super) fn pet_emote_frame(&self, now: Instant) -> Option<(usize, u32)> {
        let emote = self.pet.care.emote?;
        let frame_ms = self.pet.layout.frame_ms(emote.frames).max(1);
        let frame = (now.duration_since(emote.started).as_millis() as u64 / frame_ms) as u32 % emote.frames;
        Some((emote.row, frame))
    }

    /// Needs, level and snacks for the pet's menu.
    pub(super) fn pet_vitals_view(&self) -> Option<VitalsView> {
        let soul = self.settings.display.pet.souls.get(&self.pet_slug())?;
        soul.persona.as_ref()?;
        let vitals = &soul.vitals;
        let level = vitals.level();
        let (zh, en) = crate::pet_life::level_name(level);
        Some(VitalsView {
            fullness: vitals.fullness / 100.,
            mood: vitals.mood / 100.,
            energy: vitals.energy / 100.,
            level,
            level_name: if is_english() { en } else { zh },
            progress: vitals.level_progress(),
            affection: vitals.affection,
            next_level: vitals.next_level_at(),
            treats: crate::pet_life::TREATS.map(|treat| vitals.stash(treat)),
            asleep: self.pet.care.asleep,
        })
    }

    pub(super) fn pet_redecode(&mut self, cx: &mut Context<Self>) {
        self.pet.redecode = true;
        self.pet_repaint(cx);
    }

    pub(super) fn pet_care_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pet.redecode) {
            self.pet_decode(window, cx);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct VitalsView {
    pub fullness: f32,
    pub mood: f32,
    pub energy: f32,
    pub level: usize,
    pub level_name: &'static str,
    pub progress: f32,
    pub affection: f32,
    pub next_level: Option<f32>,
    /// Stash per kind, in `TREATS` order.
    pub treats: [u32; 5],
    pub asleep: bool,
}

impl Desktop {
    pub(super) fn pet_show_performance(&mut self, name: &str, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.display.pet.placement == crate::settings::PetPlacement::Window
            && !self.pet_behavior(name).is_some_and(|steps| steps.iter().any(crate::pet_behavior::Step::needs_desktop))
        {
            self.close_settings(window, cx);
        }
        self.pet_perform(name, label, cx);
    }

    /// Settings → moves: show a move now, saying so, or why not.
    pub(super) fn pet_perform(&mut self, name: &str, label: &str, cx: &mut Context<Self>) {
        if !self.pet_action_available(name) { return; }
        if !self.pet_world_active() && self.pet_behavior(name).is_some_and(|s|s.iter().any(crate::pet_behavior::Step::needs_desktop)) {
            self.banner = Some(tr("把我放到桌面上才能玩这个哦").into());
            cx.notify();
            return;
        }
        if self.settings.display.pet.placement == crate::settings::PetPlacement::Window && self.settings_open {
            self.banner = Some(tr("宠物在窗口内时，设置页打开期间它是隐藏的；关掉设置就能看到它表演").into());
            self.pet_stop_routine();
            self.pet_request_manual_action(name);
            return;
        }
        if let Some(kind) = super::pet_habits::world_play(name) {
            self.pet_preview_play(kind, cx);
            return;
        }
        if self.pet_defer_until_landing(name, cx) {
            let line = if is_english() { "Right after I land~" } else { "落地就来～" };
            self.pet_say(line.to_owned(), None, BubbleKind::Info);
        } else {
            self.pet_stop_routine();
            let line = if self.pet_request_manual_action(name) { format!("{label}～") }
                else if is_english() { "Let me get my footing first~".to_owned() }
                else { "等我先站稳～".to_owned() };
            let kind = if self.has_routine() { BubbleKind::Performance } else { BubbleKind::Info };
            self.pet_say(line, None, kind);
        }
        self.pet.view.pops += 1;
        self.pet_repaint(cx);
    }
}
