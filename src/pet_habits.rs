//! Habits in motion: the client side of `pet_rules`. Things that happen
//! (a pat, a finished task, a new song) call [`Desktop::pet_habit`]; states
//! that build up over time (the owner away or hard at work, a time of day,
//! the odd random moment, the app in front, the battery) are watched on the
//! brain's beat. A rule that fits, is in its hours, off cooldown and wins its
//! dice roll plays its move — through the desktop games when the move is one
//! (climb, peek, push…), as an emote otherwise.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use chrono::{Datelike, Timelike};

use super::{Desktop, pet_controller::BubbleKind, pet_desktop::Play};
use crate::{
    pet_roam::Rng,
    pet_rules::{MoveRule, On},
    pet_senses, pet_windows,
};

/// Away this long, the owner has stepped out.
const AWAY_SECS: u64 = 60;
/// A break this long ends a working stretch.
const BREAK_SECS: u64 = 5 * 60;
/// Between two habits the owner didn't cause, at least this.
const CALM: Duration = Duration::from_secs(90);

const EMOTES: [&str; 7] = ["wave", "jump", "happy", "sad", "think", "wait", "run"];

#[derive(Default)]
pub(super) struct Habits {
    fired: HashMap<String, Instant>,
    last: Option<Instant>,
    started: bool,
    away_since: Option<Instant>,
    working_since: Option<Instant>,
    /// Rules already fired in this stretch away / at work.
    stretch: HashSet<String>,
    minute: Option<u32>,
    app: Option<String>,
    charging: Option<bool>,
    /// The state the brain last said it is in.
    feel: Option<String>,
    rng: Rng,
}

impl Desktop {
    fn pet_habits_on(&self) -> bool {
        self.settings.display.pet.play.habits && self.pet_visible()
    }

    fn pet_rules(&self) -> Vec<MoveRule> {
        self.settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .map(|soul| soul.rules.iter().filter(|rule| rule.live()).cloned().collect())
            .unwrap_or_default()
    }

    /// Something happened: a habit may answer it.
    pub(super) fn pet_habit(&mut self, on: On) -> bool {
        self.pet_habit_if(on, |_| true)
    }

    fn pet_habit_if(&mut self, on: On, fits: impl Fn(&MoveRule) -> bool) -> bool {
        if !self.pet_habits_on() || (self.pet.care.asleep && !on.personal()) {
            return false;
        }
        let now = Instant::now();
        if !on.personal() && self.pet.habits.last.is_some_and(|at| now.duration_since(at) < CALM) {
            return false;
        }
        let local = chrono::Local::now();
        let (hour, weekday) = (local.hour(), local.weekday().num_days_from_monday());
        let mut candidates: Vec<MoveRule> = self
            .pet_rules()
            .into_iter()
            .filter(|rule| rule.kind() == Some(on) && fits(rule) && rule.in_window(hour, weekday))
            .filter(|rule| {
                self.pet.habits.fired.get(&rule.id).is_none_or(|at| now.duration_since(*at).as_secs() >= rule.cooldown_secs())
            })
            .filter(|rule| self.pet_habit_playable(&rule.play))
            .collect();
        while !candidates.is_empty() {
            let pick = (self.pet.habits.rng.next() * candidates.len() as f64) as usize;
            let rule = candidates.swap_remove(pick.min(candidates.len() - 1));
            // A roll that misses still counts: the rule sits out its cooldown.
            if self.pet.habits.rng.next() as f32 > rule.chance() {
                self.pet.habits.fired.insert(rule.id, now);
                continue;
            }
            if self.pet_habit_play(&rule.play) {
                if matches!(on, On::Idle | On::Busy) { self.pet.habits.stretch.insert(rule.id.clone()); }
                self.pet.habits.last = Some(now);
                if !rule.say.is_empty() && self.pet.bubble.is_none() {
                    self.pet_say(rule.say.clone(), None, BubbleKind::Info);
                    // So her next reply doesn't say the same thing again.
                    let (id, say) = (&rule.id, &rule.say);
                    self.pet_brain_aside(crate::i18n::format_text!("你的习惯 {id} 刚说了：「{say}」", "Your habit {id} just said: “{say}”"));
                }
                self.pet.habits.fired.insert(rule.id, now);
                return true;
            }
        }
        false
    }

    fn pet_habit_playable(&self, name: &str) -> bool {
        if !self.pet_action_available(name) || self.pet_behavior(name).is_some() && !self.pet_free_for_habit() { return false; }
        name.strip_prefix("game:").is_some_and(|id| self.pet_game(id).is_some()) || self.pet_behavior(name).is_some() || world_play(name).is_some() || EMOTES.contains(&name) || self.pet.move_rows.contains_key(name)
    }

    fn pet_habit_play(&mut self, name: &str) -> bool {
        if let Some(game) = name.strip_prefix("game:") {
            if self.pet_game(game).is_none() || self.pet.games.invite.is_some() || self.pet_game_open_now() {
                return false;
            }
            self.pet_game_invite(crate::pet_games::Invite { game: game.to_owned(), say: None }, false);
            return true;
        }
        if self.pet_action_needs_companion(name) {
            let visible=self.visible_members();
            if visible.is_empty() {return false;}
            let index=visible.iter().position(|id|id==&self.pet.cast.last_partner).map_or(0,|i|(i+1)%visible.len());
            let id=&visible[index];
            if self.with_member(id,|this|this.pet_request_action(name))==Some(true) {
                self.pet.cast.last_partner=id.clone();return true;
            }
            return false;
        }
        self.pet_request_action(name)
    }

    /// Settings → a habit's "try": the same thing the habit does, with the
    /// games' own feedback when one can't start.
    pub(super) fn pet_habit_try(&mut self, name: &str, label: &str, cx: &mut gpui::Context<Self>) {
        if name.starts_with("game:") {
            self.pet_habit_play(name);
            self.pet_repaint(cx);
        } else {
            self.pet_perform(name, label, cx);
        }
    }

    /// The brain named its state: a new one may set off a habit.
    pub(super) fn pet_feel(&mut self, feel: String) {
        if self.pet.habits.feel.as_deref() == Some(feel.as_str()) {
            return;
        }
        self.pet.habits.feel = Some(feel.clone());
        self.pet_habit_if(On::Feel, |rule| rule.feel == feel);
    }

    /// On the brain's beat: watch what builds up over time.
    pub(super) fn pet_habits_tick(&mut self) {
        if !self.pet_habits_on() {
            return;
        }
        let rules = self.pet_rules();
        let now = Instant::now();
        if !self.pet.habits.started && self.pet_share_ready() && self.pet_free_for_habit() {
            self.pet.habits.started = true;
            self.pet_habit(On::Start);
        }
        self.pet_habits_presence(&rules, now);
        let local = chrono::Local::now();
        let minute = local.hour() * 60 + local.minute();
        if self.pet.habits.minute.replace(minute) != Some(minute) {
            // Once a minute: the clock and the dice.
            self.pet_habit_if(On::Time, |rule| rule.at_minute() == Some(minute));
            let roll = self.pet.habits.rng.next();
            self.pet_habit_if(On::Random, |rule| roll < 1. / f64::from(if rule.every == 0 { 30 } else { rule.every.max(1) }));
        }
        if rules.iter().any(|rule| rule.kind() == Some(On::App)) {
            self.pet_habits_app();
        }
        if rules.iter().any(|rule| matches!(rule.kind(), Some(On::Battery | On::Charging))) {
            self.pet_habits_power();
        }
    }

    /// The owner stepping away, coming back, and working without a break.
    fn pet_habits_presence(&mut self, rules: &[MoveRule], now: Instant) {
        let idle = pet_senses::idle_secs();
        let habits = &mut self.pet.habits;
        if idle >= BREAK_SECS {
            habits.working_since = None;
        }
        if idle >= AWAY_SECS {
            habits.away_since.get_or_insert(now - Duration::from_secs(idle));
            let away = idle / 60;
            let due: Vec<String> = rules
                .iter()
                .filter(|rule| rule.kind() == Some(On::Idle) && u64::from(rule.minutes(10)) <= away && !habits.stretch.contains(&rule.id))
                .map(|rule| rule.id.clone())
                .collect();
            if !due.is_empty() { self.pet_habit_if(On::Idle, |rule| due.contains(&rule.id)); }
            return;
        }
        habits.working_since.get_or_insert(now);
        if let Some(since) = habits.away_since.take() {
            habits.stretch.clear();
            let away = now.duration_since(since).as_secs() / 60;
            self.pet_habit_if(On::Back, |rule| u64::from(rule.minutes(5)) <= away);
            return;
        }
        let worked = self.pet.habits.working_since.map_or(0, |since| now.duration_since(since).as_secs() / 60);
        let stretch = &self.pet.habits.stretch;
        let due: Vec<String> = rules
            .iter()
            .filter(|rule| rule.kind() == Some(On::Busy) && u64::from(rule.minutes(60)) <= worked && !stretch.contains(&rule.id))
            .map(|rule| rule.id.clone())
            .collect();
        if !due.is_empty() { self.pet_habit_if(On::Busy, |rule| due.contains(&rule.id)); }
    }

    fn pet_habits_app(&mut self) {
        let Some(focus) = pet_senses::focus().filter(|focus| !focus.private()) else { return };
        let name = focus.describe().to_lowercase();
        if self.pet.habits.app.as_deref() == Some(name.as_str()) {
            return;
        }
        let before = self.pet.habits.app.replace(name.clone()).unwrap_or_default();
        self.pet_habit_if(On::App, |rule| {
            let wanted = rule.app.to_lowercase();
            !wanted.is_empty() && name.contains(&wanted) && !before.contains(&wanted)
        });
    }

    fn pet_habits_power(&mut self) {
        let power = pet_windows::power();
        let plugged = self.pet.habits.charging.replace(power.charging);
        if plugged == Some(false) && power.charging {
            self.pet_habit(On::Charging);
        }
        if let Some(percent) = power.percent.filter(|_| !power.charging) {
            self.pet_habit_if(On::Battery, |rule| u32::from(percent) <= if rule.pct == 0 { 20 } else { rule.pct });
        }
    }
}

/// Moves that are desktop games rather than a strip played in place.
pub(super) fn world_play(name: &str) -> Option<Play> {
    Some(match name {
        "climb" | "hang" => Play::Climb,
        "peek" => Play::Peek,
        "push" => Play::Push,
        "sit" | "windows" => Play::Windows,
        "taskbar" => Play::Taskbar,
        "chase" => Play::Chase,
        _ => return None,
    })
}
