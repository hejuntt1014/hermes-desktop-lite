//! Little things the pet does along with you: taps along while you type,
//! dances when music plays, frets about a low battery or a busy CPU, keeps
//! a pomodoro with you, rings your reminders, and eats files you drop on it
//! (then asks what you want done with them).

use crate::i18n::text as tr;

use std::{
    collections::VecDeque,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::Context;

use crate::{
    i18n::is_english,
    pet::PetState,
    pet_roam::Rng,
    pet_windows::{self, NowPlaying},
};

use super::{
    Desktop,
    pet_controller::{Beat, BubbleKind},
    pet_desktop::Pose,
};

const MUSIC_EVERY: Duration = Duration::from_secs(4);
const SYSTEM_EVERY: Duration = Duration::from_secs(5);
const TYPING_WINDOW: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Pomodoro {
    pub focus: bool,
    pub until: Instant,
}

#[derive(Default)]
pub(super) struct Fun {
    pub(super) typing: VecDeque<Instant>,
    last_input: Option<u32>,
    music: Option<NowPlaying>,
    music_job: bool,
    music_at: Option<Instant>,
    dance_until: Option<Instant>,
    next_dance: Option<Instant>,
    system_at: Option<Instant>,
    cpu: Option<(u64, u64, u64)>,
    hot: u8,
    hot_warned: Option<Instant>,
    battery_warned: Option<Instant>,
    pub pomodoro: Option<Pomodoro>,
    /// Previewing "type along" or "dance" from Settings.
    pub preview_until: Option<Instant>,
    pub preview_dance: bool,
    /// Files dropped on the pet, waiting for what to do with them.
    pub files: Vec<PathBuf>,
    rng: Rng,
    last_second: u64,
}

impl Desktop {
    /// Once per animation tick. Returns whether something visible changed
    /// (the pomodoro clock ticking over).
    pub(super) fn pet_fun_tick(&mut self, now: Instant, cx: &mut Context<Self>) -> bool {
        let play = self.settings.display.pet.play.clone();
        let was_typing = self.pet_typing();
        self.pet_fun_typing(now);
        if self.pet_typing() && !was_typing {
            self.pet_habit(crate::pet_rules::On::Typing);
        }
        if self.pet_typing() {
            self.pet_want_pose("typing");
        }
        if play.music {
            self.pet_fun_music(now, cx);
        }
        if play.system && self.pet.fun.system_at.is_none_or(|at| now.duration_since(at) >= SYSTEM_EVERY) {
            self.pet.fun.system_at = Some(now);
            self.pet_fun_system(now);
        }
        self.pet_fun_reminders();
        self.pet_fun_pomodoro(now)
    }

    /// Keyboard activity without a keyboard hook: input happened (the
    /// system's last-input tick moved) with a keyboard key pressed; clicks
    /// and scrolls never count.
    fn pet_fun_typing(&mut self, now: Instant) {
        let tick = crate::pet_senses::last_input_tick();
        let fun = &mut self.pet.fun;
        let input = tick.is_some() && tick != fun.last_input;
        if input && fun.last_input.is_some() && pet_windows::key_pressed() {
            fun.typing.push_back(now);
        }
        fun.last_input = tick;
        while fun.typing.front().is_some_and(|at| now.duration_since(*at) > TYPING_WINDOW) {
            fun.typing.pop_front();
        }
    }

    fn pet_typing(&self) -> bool {
        self.settings.display.pet.play.typing && self.pet.fun.typing.len() >= 3
    }

    fn pet_fun_music(&mut self, now: Instant, cx: &mut Context<Self>) {
        let fun = &mut self.pet.fun;
        if fun.music_job || fun.music_at.is_some_and(|at| now.duration_since(at) < MUSIC_EVERY) {
            return;
        }
        fun.music_job = true;
        fun.music_at = Some(now);
        let job = cx.background_executor().spawn(async { pet_windows::now_playing() });
        cx.spawn(async move |view, cx| {
            let playing = job.await;
            let _ = view.update(cx, |this, _| this.pet_fun_music_heard(playing));
        })
        .detach();
    }

    fn pet_fun_music_heard(&mut self, heard: Option<NowPlaying>) {
        let now = Instant::now();
        let fun = &mut self.pet.fun;
        fun.music_job = false;
        let heard = heard.filter(|music| music.playing && !music.title.is_empty());
        let new_song = heard
            .as_ref()
            .is_some_and(|music| fun.music.as_ref().is_none_or(|before| before.title != music.title));
        fun.music = heard.clone();
        let Some(music) = heard else {
            fun.dance_until = None;
            fun.next_dance = None;
            return;
        };
        if new_song {
            fun.dance_until = Some(now + Duration::from_secs(9));
            fun.next_dance = Some(now + Duration::from_secs(60 + (fun.rng.next() * 120.) as u64));
            let song = if music.artist.is_empty() {
                music.title.clone()
            } else {
                format!("{} - {}", music.title, music.artist)
            };
            self.pet_say(format!("♪ {song}"), None, BubbleKind::Info);
            self.pet_want_pose("dance");
            self.pet_habit(crate::pet_rules::On::Music);
            if self.settings.display.pet.brain.notices {
                self.pet_brain_note(
                    if is_english() { format!("The owner is listening to “{song}”") } else { format!("主人在听《{song}》") },
                    false,
                );
            }
        } else if fun.next_dance.is_some_and(|at| now >= at) {
            fun.dance_until = Some(now + Duration::from_secs(6));
            fun.next_dance = Some(now + Duration::from_secs(60 + (fun.rng.next() * 120.) as u64));
        }
    }

    fn pet_fun_system(&mut self, now: Instant) {
        let power = pet_windows::power();
        if let Some(percent) = power.percent
            && percent <= 20
            && !power.charging
            && self.pet.fun.battery_warned.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(3600))
        {
            self.pet.fun.battery_warned = Some(now);
            self.pet_say(
                if is_english() {
                    format!("Battery at {percent}%… I'm getting sleepy too")
                } else {
                    format!("电量只剩 {percent}% 了……我也好困")
                },
                None,
                BubbleKind::Info,
            );
            self.pet_play_emote("sleepy");
            self.pet_brain_note(
                if is_english() { format!("The laptop battery is at {percent}% and not charging") } else { format!("电脑电量只剩 {percent}%，没在充电") },
                false,
            );
        }
        let Some(times) = pet_windows::cpu_times() else { return };
        let load = self.pet.fun.cpu.replace(times).map(|before| pet_windows::cpu_load(before, times));
        let fun = &mut self.pet.fun;
        fun.hot = if load.is_some_and(|load| load > 0.85) { fun.hot.saturating_add(1) } else { 0 };
        if fun.hot == 4 {
            self.pet_habit(crate::pet_rules::On::Cpu);
        }
        let fun = &mut self.pet.fun;
        if fun.hot >= 4 && fun.hot_warned.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1800)) {
            fun.hot_warned = Some(now);
            self.pet_say(tr("电脑好烫……在忙什么大工程呀？").to_owned(), None, BubbleKind::Info);
            self.pet_play_emote("wait");
            self.pet_brain_note(tr("电脑的 CPU 一直满载").to_owned(), false);
        }
    }

    /// What to draw for an ongoing activity, if any (typing along, dancing,
    /// focusing with the pomodoro).
    pub(super) fn pet_activity_pose(&self, now: Instant) -> Option<Pose> {
        if self.pet.fun.preview_until.is_some_and(|until| now < until) {
            return Some(if self.pet.fun.preview_dance {
                self.pet_pose("dance", false, PetState::Jump)
            } else {
                self.pet_pose("typing", false, PetState::Review)
            });
        }
        if self.pet.fun.pomodoro.is_some_and(|pomodoro| pomodoro.focus) || self.pet_typing() {
            return Some(self.pet_pose("typing", false, PetState::Review));
        }
        if self.settings.display.pet.play.music && self.pet.fun.dance_until.is_some_and(|until| now < until) {
            let mut pose = self.pet_pose("dance", false, PetState::Jump);
            pose.pace = 0.9;
            return Some(pose);
        }
        None
    }

    // ---------------------------------------------------------------------
    // Pomodoro
    // ---------------------------------------------------------------------

    pub(super) fn pet_toggle_pomodoro(&mut self) {
        if self.pet.fun.pomodoro.take().is_some() {
            self.pet_say(tr("番茄钟停下啦").to_owned(), None, BubbleKind::Info);
            return;
        }
        let minutes = self.settings.display.pet.play.focus_minutes.max(1);
        self.pet.fun.pomodoro = Some(Pomodoro {
            focus: true,
            until: Instant::now() + Duration::from_secs(u64::from(minutes) * 60),
        });
        self.pet_say(
            if is_english() { format!("Focus for {minutes} minutes, I'll keep you company!") } else { format!("专注 {minutes} 分钟，我陪着你！") },
            None,
            BubbleKind::Info,
        );
    }

    fn pet_fun_pomodoro(&mut self, now: Instant) -> bool {
        let Some(pomodoro) = self.pet.fun.pomodoro else { return false };
        let left = pomodoro.until.saturating_duration_since(now).as_secs();
        let changed = left != self.pet.fun.last_second;
        self.pet.fun.last_second = left;
        if now < pomodoro.until {
            return changed;
        }
        let play = &self.settings.display.pet.play;
        if pomodoro.focus {
            let (focus, rest) = (play.focus_minutes, play.break_minutes.max(1));
            self.pet.fun.pomodoro = Some(Pomodoro {
                focus: false,
                until: now + Duration::from_secs(u64::from(rest) * 60),
            });
            self.pet_soul().vitals.love(1.);
            if !self.pet_habit(crate::pet_rules::On::Pomodoro) {
                let name = if self.pet.move_rows.contains_key("stretch") { "stretch" } else { "jump" };
                self.pet_play_emote(name);
            }
            self.pet_say(
                if is_english() {
                    format!("{focus} minutes of focus done! Take a {rest}-minute break~")
                } else {
                    format!("专注 {focus} 分钟完成啦！休息 {rest} 分钟吧～")
                },
                None,
                BubbleKind::Answer,
            );
            self.pet.unread = true;
            self.pet_brain_note(
                if is_english() { format!("The owner finished a {focus}-minute pomodoro") } else { format!("主人完成了一个 {focus} 分钟的番茄钟") },
                false,
            );
        } else {
            self.pet.fun.pomodoro = None;
            self.pet_say(tr("休息结束，继续加油！").to_owned(), None, BubbleKind::Answer);
            self.pet_beat(Beat::Wake);
        }
        true
    }

    /// "🍅 24:59" over the pet's head while the pomodoro runs.
    pub(super) fn pet_timer_label(&self) -> Option<String> {
        let pomodoro = self.pet.fun.pomodoro?;
        let left = pomodoro.until.saturating_duration_since(Instant::now()).as_secs();
        Some(format!(
            "{} {:02}:{:02}",
            if pomodoro.focus { "🍅" } else { "☕" },
            left / 60,
            left % 60
        ))
    }

    // ---------------------------------------------------------------------
    // Reminders
    // ---------------------------------------------------------------------

    fn pet_fun_reminders(&mut self) {
        let now = chrono::Utc::now().timestamp();
        let slug = self.pet_slug();
        let Some(soul) = self.settings.display.pet.souls.get_mut(&slug) else { return };
        let due: Vec<_> = soul.reminders.iter().filter(|reminder| reminder.at <= now).cloned().collect();
        if due.is_empty() {
            return;
        }
        soul.reminders.retain(|reminder| reminder.at > now);
        for reminder in due {
            self.pet_say(format!("⏰ {}", reminder.text), None, BubbleKind::Answer);
            self.pet_play_emote("jump");
            self.pet.unread = true;
            self.pet_brain_note(
                if is_english() { format!("You reminded the owner: {}", reminder.text) } else { format!("你提醒了主人：{}", reminder.text) },
                false,
            );
        }
        self.pet.view.pops += 1;
    }

    // ---------------------------------------------------------------------
    // Feeding files and the clipboard to the brain
    // ---------------------------------------------------------------------

    pub(super) fn pet_files_dropped(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|path| path.is_file()).take(10).collect();
        if files.is_empty() {
            return;
        }
        self.pet_want_pose("eat");
        self.pet_play_emote("eat");
        self.pet.fun.files = files;
        self.pet.view.pops += 1;
        self.pet_say(tr("啊呜～吃掉啦！要我拿它做什么？").to_owned(), None, BubbleKind::Info);
        self.pet_repaint(cx);
    }

    /// What to do with the dropped files: 0 summarise, 1 translate, 2 review,
    /// 3 just tell me about it.
    pub(super) fn pet_files_ask(&mut self, what: usize, cx: &mut Context<Self>) {
        let files = std::mem::take(&mut self.pet.fun.files);
        if files.is_empty() {
            return;
        }
        let ask = match (what, is_english()) {
            (0, false) => "帮我总结一下附件的内容，抓住重点。",
            (1, false) => "帮我把附件翻译一下（中文译英文，其他语言译中文）。",
            (2, false) => "帮我看看附件里有没有问题或可以改进的地方。",
            (_, false) => "看看我给你的附件，告诉我它是什么、有什么值得注意的。",
            (0, true) => "Summarise the attached file(s), focusing on what matters.",
            (1, true) => "Translate the attached file(s) (into English, or into Chinese if already English).",
            (2, true) => "Review the attached file(s) for problems or improvements.",
            (_, true) => "Look at what I attached and tell me what it is and anything notable.",
        };
        if self.pet_brain_ask_with(ask, files, cx) {
            self.pet_say(tr("让我嚼一嚼～").to_owned(), None, BubbleKind::Info);
        } else {
            self.pet_say(tr("我现在有点忙，等会儿再喂我吧").to_owned(), None, BubbleKind::Info);
        }
        self.pet_repaint(cx);
    }

    pub(super) fn pet_files_cancel(&mut self) {
        self.pet.fun.files.clear();
    }

    pub(super) fn pet_ask_clipboard(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            self.pet_say(tr("剪贴板里没有文字哦").to_owned(), None, BubbleKind::Info);
            return;
        }
        let clipped: String = text.chars().take(6000).collect();
        let ask = if is_english() {
            format!("Help me with this text from my clipboard (explain, translate or summarise — whatever is most useful):\n\n{clipped}")
        } else {
            format!("帮我看看剪贴板里的这段内容（解释、翻译或总结，你判断哪个最有用）：\n\n{clipped}")
        };
        if self.pet_brain_ask_with(&ask, Vec::new(), cx) {
            self.pet_say(tr("让我想想～").to_owned(), None, BubbleKind::Info);
            self.pet_play_emote("think");
        } else {
            self.pet_say(tr("我现在有点忙，等会儿再问我吧").to_owned(), None, BubbleKind::Info);
        }
    }
}

impl Desktop {
    /// Settings → "computer status" → try: say what she senses right now.
    pub(super) fn pet_fun_report_system(&mut self) {
        let power = pet_windows::power();
        let load = match (self.pet.fun.cpu, pet_windows::cpu_times()) {
            (Some(before), Some(after)) => Some(pet_windows::cpu_load(before, after)),
            _ => None,
        };
        let battery = match power.percent {
            Some(percent) if is_english() => format!("battery {percent}%{}", if power.charging { " (charging)" } else { "" }),
            Some(percent) => format!("电量 {percent}%{}", if power.charging { "（充电中）" } else { "" }),
            None if is_english() => "plugged in".to_owned(),
            None => "插着电源".to_owned(),
        };
        let cpu = load.map_or_else(String::new, |load| format!(" · CPU {:.0}%", load * 100.));
        self.pet_say(format!("{battery}{cpu}"), None, BubbleKind::Info);
    }
}
