//! The pet's brain: one ordinary Hermes conversation per pet and device in the default
//! profile, fed by Lite. Everything the pet notices lands in a timestamped
//! inbox; a slow pump batches it into one report per cooldown (sooner for
//! urgent things), attaches a screenshot when allowed, and reads the brain's
//! `<pet>` block back into speech, moves and mood. The conversation is a
//! normal session: the owner can open it, chat with the pet, switch its
//! model, or see exactly what it was told.

use crate::i18n::text as tr;

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{Context, Task, Window};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    i18n::is_english,
    pet::PET_PROFILE,
    pet_life::{LearnedAction, PetSoul},
    pet_mind::{self, Birth, Lang, Report, SKILL_VERSION},
    pet_senses::{self, Focus},
    session::{Session, string},
    settings::{LaunchOptions, Prepared},
};

use super::{Desktop, pet_controller::{BubbleKind, PetCall}, rpc_error};
use super::pet_skills::PetSkill;

const PUMP: Duration = Duration::from_secs(4);
/// Urgent notes still wait this long after the last report.
const URGENT_GAP: Duration = Duration::from_secs(25);
/// A reply that never comes is given up on after this long.
const REPLY_TIMEOUT: Duration = Duration::from_secs(8 * 60);
const INBOX_CAP: usize = 30;
/// The focused window must hold still this long before it is reported.
const WINDOW_SETTLE: Duration = Duration::from_secs(25);
/// … and this long before it is worth a screenshot.
/// Never two glances closer than this.
const MIN_GLANCE_GAP: Duration = Duration::from_secs(120);
/// Glances kept for one report.
const GLANCES_PER_REPORT: usize = 3;
/// Fingerprints this close mean the screen barely changed.
const SAME_SCREEN_BITS: u32 = 4;
const AWAY_AFTER_SECS: u64 = 10 * 60;
const GLANCE_SIDE: u32 = 1280;
/// Failed attaches in a row before the brain session is considered gone.
const ATTACH_FAILURES: u32 = 4;

struct Waiting {
    since: Instant,
}

/// Something desktop play or an outfit change wants drawn.
#[derive(Clone)]
enum Wanted {
    Pose { name: String, look: String, manual: bool },
    Redraw { action: LearnedAction, look: String, manual: bool },
}

impl Wanted {
    fn target(&self) -> (&str, &str) {
        match self {
            Self::Pose { name, look, .. } => (look, name),
            Self::Redraw { action, look, .. } => (look, &action.name),
        }
    }
}

#[derive(Default)]
pub(super) struct Brain {
    inbox: Vec<(String, String)>,
    urgent: bool,
    dropped: usize,
    last_sent: Option<Instant>,
    creating: Option<String>,
    waiting: Option<Waiting>,
    /// The owner is talking to the pet in its conversation right now.
    owner_turn: bool,
    /// The pending turn answers the owner's quick-ask question.
    asking: bool,
    /// The pending turn answers a game's question (`pet.ask`).
    pub game_asking: bool,
    persona_dirty: bool,
    attach_failures: u32,
    focus: Option<Focus>,
    focus_since: Option<Instant>,
    reported_focus: Option<String>,
    glanced_focus: Option<String>,
    last_glance: Option<Instant>,
    last_fingerprint: Option<u64>,
    /// Screenshots waiting for the next report, with captions.
    glances: Vec<(PathBuf, String)>,
    /// How long the current window must hold before a glance (randomised).
    settle: Duration,
    next_peek: Option<Instant>,
    rng: crate::pet_roam::Rng,
    glancing: bool,
    away_since: Option<Instant>,
    pump: Option<Task<()>>,
    /// The brain conversation carries its 🐾 title (re-applied once per run,
    /// since the gateway auto-titles new conversations after the first turn).
    titled: bool,
    title_attempts: u8,
    /// Poses desktop play wanted but she hasn't learned yet, taught one at
    /// a time when the brain is free.
    poses: std::collections::VecDeque<Wanted>,
    /// The teach log changed outside a cx (saved on the next pump).
    dirty: bool,
    /// The moves being drawn right now: (look/name key, name, label).
    teaching: Vec<(String, String, String)>,
    /// Learned moves being downloaded.
    fetching: HashSet<String>,
    /// Downloaded move strips by name.
    pub moves: BTreeMap<String, Arc<Vec<u8>>>,
}

impl Brain {
    pub(super) fn last_report(&self) -> Option<Instant> {
        self.last_sent
    }

    pub(super) fn thinking(&self) -> bool {
        self.waiting.is_some()
    }

    pub(super) fn creation_lost(&mut self, slug: &str) {
        if self.creating.as_deref() == Some(slug) {
            self.creating = None;
        }
    }

    pub(super) fn switched_pet(&mut self) {
        self.titled = false;
        self.title_attempts = 0;
        self.moves.clear();
        self.poses.clear();
        self.teaching.clear();
        self.waiting = None;
        self.owner_turn = false;
        self.inbox.clear();
        self.asking = false;
        self.game_asking = false;
        self.persona_dirty = false;
    }
}

/// "🐾 小可酱的小脑袋 · DESKTOP-PC": every computer's Lite grows its own
/// brain in the shared default profile, so the device keeps them apart.
fn brain_title(name: &str) -> String {
    format!("🐾 {name}{} · {}", tr("的小脑袋"), pet_senses::device_name())
}

/// Older clients' brains, which aren't in the gateway's brain list: by
/// title ("🐾 <name>的小脑袋 · <device>", maybe with " · <slug>" after it).
fn is_brain_title(title: &str) -> bool {
    let Some((pet, _)) = title.strip_prefix("🐾 ").and_then(|title| title.split_once(" · ")) else {
        return false;
    };
    pet.ends_with("的小脑袋") || pet.ends_with("'s little brain")
}

fn lang() -> Lang {
    Lang { english: is_english() }
}

fn now_label() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Move drawings downloaded at the same time.
const FETCH_AT_ONCE: usize = 2;

/// A move (what is taught or redrawn) is keyed by look and name.
pub(super) fn move_key(look: &str, name: &str) -> String {
    format!("{look}/{name}")
}

/// One drawing of a move: a redraw is a new drawing with a new key, so a
/// stale copy is never mistaken for the current one.
fn drawing_key(look: &str, name: &str, at: i64) -> String {
    format!("{}@{at}", move_key(look, name))
}

/// When a move's current description (`pet_life::POSES`) took effect, for
/// moves whose earlier drawings no longer fit how the client uses them (unix
/// seconds): older drawings are redrawn from it. None: any drawing will do.
fn drawn_since(name: &str) -> Option<i64> {
    match name {
        "sit" => Some(1_795_966_000),
        "push" | "climb" | "hang" => Some(1_795_970_600),
        // No guide line any more: she leans out, placed by her outline.
        "peek" => Some(1_796_047_200),
        "pull" => Some(0),
        _ => None,
    }
}

impl Desktop {
    /// The soul on screen: an outfit maps back to the pet it belongs to.
    pub(super) fn pet_slug(&self) -> String {
        let slug = if self.pet.meta.slug.is_empty() { "pet" } else { self.pet.meta.slug.as_str() };
        self.settings.display.pet.outfit_of.get(slug).cloned().unwrap_or_else(|| slug.to_owned())
    }

    pub(super) fn pet_soul(&mut self) -> &mut PetSoul {
        let slug = self.pet_slug();
        self.settings.display.pet.souls.entry(slug).or_default()
    }

    pub(super) fn pet_brain_key(&self) -> Option<&str> {
        self.settings.display.pet.souls.get(&self.pet_slug())?.brain_session.as_deref()
    }

    pub(super) fn pet_brain_sessions(&self) -> HashSet<&str> {
        let local = self.settings.display.pet.souls.values().filter_map(|soul| soul.brain_session.as_deref());
        // Every device's brains, as they listed them on the gateway.
        let registered = self.pet.share.brains.iter().map(String::as_str);
        let listed = self.rows.iter().filter(|row| is_brain_title(&row.title)).map(|row| row.id.as_str());
        let tabs = self.workspace().into_iter().flat_map(|workspace| &workspace.tabs)
            .filter(|tab| is_brain_title(&tab.title)).filter_map(|tab| tab.session.as_deref());
        local.chain(registered).chain(listed).chain(tabs).collect()
    }

    fn pet_brain_ready(&self) -> bool {
        let prefs = &self.settings.display.pet;
        prefs.brain.enabled
            && prefs.show
            && self.pet.meta.enabled
            && self.pet_share_ready()
            && self.out.is_some()
            && prefs.souls.get(&self.pet_slug()).is_some_and(|soul| soul.persona.is_some())
    }

    /// Something the pet noticed. Urgent notes are reported sooner.
    pub(super) fn pet_brain_note(&mut self, text: String, urgent: bool) {
        if !self.pet_brain_ready() {
            return;
        }
        let brain = &mut self.pet.brain;
        if brain.inbox.last().is_some_and(|(_, last)| *last == text) {
            return;
        }
        brain.inbox.push((now_label(), text));
        if brain.inbox.len() > INBOX_CAP {
            brain.inbox.remove(0);
            brain.dropped += 1;
        }
        brain.urgent |= urgent;
    }

    pub(super) fn pet_brain_persona_changed(&mut self) {
        self.pet.brain.persona_dirty = true;
        self.pet.brain.urgent = true;
    }

    pub(super) fn pet_brain_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        pet_senses::sweep_old_glances();
        if self.pet.brain.pump.is_some() {
            return;
        }
        self.pet.brain.pump = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(PUMP).await;
                if view.update_in(cx, |this, window, cx| {
                    this.pet_maybe_meet(window, cx);
                    this.pet_brain_pump(cx);
                }).is_err() {
                    break;
                }
            }
        }));
    }

    pub(super) fn pet_brain_offline(&mut self) {
        let brain = &mut self.pet.brain;
        brain.creating = None;
        brain.waiting = None;
        brain.attach_failures = 0;
        brain.fetching.clear();
        brain.glancing = false;
    }

    /// One beat of the brain: look around, keep the session alive, read a
    /// finished reply, and send the next report when it's time.
    pub(super) fn pet_brain_pump(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.pet.brain.dirty) {
            self.schedule_save(cx);
        }
        self.pet_outfit_pending(cx);
        self.pet_share_tick(cx);
        self.pet_habits_tick();
        self.pet_games_tick(cx);
        if !self.pet_brain_ready() {
            return;
        }
        self.pet_check_skill(PetSkill::Games, cx);
        let evolve = self.settings.display.pet.brain.evolve;
        if evolve {
            self.pet_check_skill(PetSkill::Evolution, cx);
        }
        self.pet_brain_senses(cx);
        let Some(key) = self.pet_brain_key().map(str::to_owned) else {
            if self.pet.brain.creating.is_none() {
                self.pet_brain_create();
            }
            return;
        };
        if !self.pet_brain_attached(&key) {
            return;
        }
        self.pet_brain_title(&key, cx);
        self.pet_brain_read(&key);
        if self.pet.brain.waiting.is_some() || self.pet.brain.owner_turn {
            return;
        }
        let session = &self.sessions[&key];
        if session.running || session.submitting || session.loading {
            return;
        }
        let born = self.settings.display.pet.souls.get(&self.pet_slug()).is_some_and(|soul| soul.brain_born);
        if !born {
            self.pet_brain_birth(&key, cx);
            return;
        }
        let soul = &self.settings.display.pet.souls[&self.pet_slug()];
        let games_attachment = self.pet.skills.use_attachment(PetSkill::Games)
            && soul.games_skill < crate::pet_games::SKILL_VERSION;
        let legacy_evolution = self.pet.skills.use_attachment(PetSkill::Evolution);
        let evolution_attachment = evolve && legacy_evolution && soul.skill_version < SKILL_VERSION;
        let send_skill = games_attachment || evolution_attachment;
        if !send_skill && self.pet.brain.inbox.is_empty() && !self.pet.brain.persona_dirty {
            self.pet_teach_wanted(cx);
            if self.pet.brain.waiting.is_some() {
                return;
            }
        }
        let level_up = self.pet_brain_level_up();
        let brain = &self.pet.brain;
        let cooldown = Duration::from_secs(u64::from(self.settings.display.pet.brain.report_secs.max(30)));
        let since = brain.last_sent.map_or(Duration::MAX, |at| at.elapsed());
        let due = (send_skill || !brain.inbox.is_empty() || brain.persona_dirty)
            && (since >= cooldown || ((brain.urgent || level_up) && since >= URGENT_GAP));
        if due && !brain.glancing {
            self.pet_brain_report(&key, cx);
        }
    }

    // ---------------------------------------------------------------------
    // Session
    // ---------------------------------------------------------------------

    fn pet_brain_create(&mut self) {
        let slug = self.pet_slug();
        let mut params = hermes_client_core::create(self.canonical, &Uuid::new_v4().to_string());
        params["profile"] = json!(PET_PROFILE);
        if let Some(title) = self.pet_brain_wanted_title(None) {
            params["title"] = json!(title);
        }
        if self.call("session.create", params, super::Call::Pet(PetCall::BrainCreate(slug.clone()))) {
            self.pet.brain.creating = Some(slug);
        }
    }

    pub(super) fn pet_brain_created(&mut self, slug: String, response: &Value, error: Option<&Value>, cx: &mut Context<Self>) {
        if self.pet.brain.creating.as_deref() != Some(slug.as_str()) {
            return;
        }
        self.pet.brain.creating = None;
        let runtime = string(response, "session_id");
        if let Some(error) = error {
            self.pet.error = Some(format!("{} · {}", tr("宠物大脑没能创建会话"), rpc_error(error)).into());
            return;
        }
        if runtime.is_empty() {
            return;
        }
        let key = response["stored_session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .unwrap_or(runtime)
            .to_owned();
        let mut session = Session::default();
        session.replace_snapshot(response, self.canonical, false);
        session.profile = PET_PROFILE.to_owned();
        if !self.canonical {
            session.epoch = self.process_epoch.clone();
        }
        session.parked.extend(self.unbound.remove(runtime).unwrap_or_default());
        self.sessions.insert(key.clone(), session);
        self.end_attach(&key);
        self.aliases.insert(runtime.to_owned(), key.clone());
        let soul = self.settings.display.pet.souls.entry(slug).or_default();
        soul.brain_session = Some(key.clone());
        soul.brain_born = false;
        soul.skill_version = 0;
        self.pet.brain.attach_failures = 0;
        self.persist(cx);
        self.pet.brain.titled = false;
        self.pet.brain.title_attempts = 0;
        self.pet_brains_soon();
    }

    /// Give the brain conversation a recognisable title in the session list.
    /// The gateway auto-titles a conversation after its first turn, so this
    /// runs after replies until the list shows the pet's title.
    fn pet_brain_title(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.pet.brain.titled || self.pet.brain.title_attempts >= 3 {
            return;
        }
        let Some(title) = self.pet_brain_wanted_title(Some(key)) else { return };
        let current = self.rows.iter().find(|row| row.id == key).map(|row| row.title.to_string());
        if current.as_deref() == Some(title.as_str()) {
            self.pet.brain.titled = true;
            return;
        }
        self.pet.brain.title_attempts += 1;
        self.rename_pet_brain(key, &title, cx);
    }

    /// Session titles are unique on the gateway: a second pet with the same
    /// name on this device (or a brain grown again) takes its slug too, or
    /// the gateway drops the title and names the conversation itself.
    fn pet_brain_wanted_title(&self, key: Option<&str>) -> Option<String> {
        let slug = self.pet_slug();
        let name = &self.settings.display.pet.souls.get(&slug)?.persona.as_ref()?.name;
        let title = brain_title(name);
        let taken = self.rows.iter().any(|row| Some(row.id.as_str()) != key && row.title.as_ref() == title);
        Some(if taken { format!("{title} · {slug}") } else { title })
    }

    fn rename_pet_brain(&mut self, key: &str, title: &str, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        let title = title.to_owned();
        let id = key.to_owned();
        let job = self.runtime.spawn(async move { gateway.patch_session(&id, PET_PROFILE, json!({"title": title})).await });
        // The gateway announces the new title (session.updated); the list follows.
        cx.background_executor().spawn(async move { let _ = job.await; }).detach();
    }

    /// Keep the brain conversation attached so its replies stream in.
    fn pet_brain_attached(&mut self, key: &str) -> bool {
        let session = self.sessions.entry(key.to_owned()).or_default();
        if session.profile.is_empty() {
            session.profile = PET_PROFILE.to_owned();
        }
        if session.attached {
            self.pet.brain.attach_failures = 0;
            return true;
        }
        if session.loading {
            return false;
        }
        let gone = session.error.as_deref().is_some_and(|error| {
            let error = error.to_lowercase();
            ["not found", "no such", "unknown session", "不存在", "未找到"].iter().any(|needle| error.contains(needle))
        });
        if gone {
            self.pet.brain.attach_failures += 1;
            if self.pet.brain.attach_failures >= ATTACH_FAILURES {
                // The conversation was deleted (or can't be opened any more):
                // grow a new brain. Persona, needs and moves stay with the pet.
                self.pet.brain.attach_failures = 0;
                let soul = self.pet_soul();
                soul.brain_session = None;
                soul.brain_born = false;
                return false;
            }
        }
        self.attach(key, false);
        false
    }

    // ---------------------------------------------------------------------
    // Messages
    // ---------------------------------------------------------------------

    fn pet_brain_send(&mut self, key: &str, text: String, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !self.sessions.contains_key(key) {
            return;
        }
        self.pet.brain.waiting = Some(Waiting { since: Instant::now() });
        self.pet.brain.last_sent = Some(Instant::now());
        let prepared = Prepared {
            id: Uuid::new_v4().to_string(),
            text,
            legacy: false,
            launch: LaunchOptions::default(),
            staging: !files.is_empty(),
            files,
            file_refs: Vec::new(),
            pictures: Default::default(),
            picture_urls: Default::default(),
            queued: false,
            skill: None,
        };
        self.start_submission(key.to_owned(), prepared, cx);
    }

    fn pet_skill_file() -> Option<PathBuf> {
        let dir = std::env::temp_dir().join("hermes-pet-skill");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("SKILL.md");
        std::fs::write(&path, pet_mind::SKILL_MD).ok()?;
        Some(path)
    }

    fn pet_games_skill_file() -> Option<PathBuf> {
        let dir = std::env::temp_dir().join("hermes-pet-skill");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("pet-games-SKILL.md");
        std::fs::write(&path, crate::pet_games::SKILL_MD).ok()?;
        Some(path)
    }

    fn pet_brain_birth(&mut self, key: &str, cx: &mut Context<Self>) {
        let prefs = self.settings.display.pet.brain.clone();
        let slug = self.pet_slug();
        let look = self.pet_look();
        let soul = self.pet_soul().clone();
        let Some(persona) = soul.persona.as_ref() else { return };
        let files: Vec<_> = if prefs.evolve && self.pet.skills.use_attachment(PetSkill::Evolution) {
            Self::pet_skill_file().into_iter().collect()
        } else {
            Vec::new()
        };
        let installs = !files.is_empty();
        let mut text = pet_mind::birth_message(
            &Birth {
                persona,
                slug: &slug,
                evolve: prefs.evolve,
                evolve_cap: prefs.evolve_cap,
                screenshots: prefs.screenshot,
                known_moves: soul.learned.iter().map(|action| action.name.clone()).collect(),
                device: pet_senses::device_name(),
            },
            installs, lang(),
        );
        if prefs.evolve {
            text.push_str("\n\n");
            text.push_str(&pet_mind::look_brief(&slug, &look, lang()));
        }
        text.push_str("\n\n");
        text.push_str(&crate::pet_games::skill_brief(&slug, is_english(), false));
        let soul = self.pet_soul();
        soul.brain_born = true;
        if installs {
            soul.skill_version = SKILL_VERSION;
        }
        soul.announced_level = soul.vitals.level();
        soul.contract = pet_mind::CONTRACT_VERSION;
        self.pet.brain.persona_dirty = false;
        self.persist(cx);
        self.pet_brain_send(key, text, files, cx);
        // A new pet learns all her desktop moves straight away, one per turn,
        // instead of meeting each one the first time a game needs it.
        self.pet_want_all_poses();
    }

    /// Queue every desktop move she doesn't know yet.
    pub(super) fn pet_want_all_poses(&mut self) {
        for (name, ..) in crate::pet_life::POSES {
            self.pet_want_pose(name);
        }
    }

    /// A level the brain hasn't heard about yet: tell it, and invite an
    /// evolution when allowed.
    fn pet_brain_level_up(&mut self) -> bool {
        let level = self.pet_soul().vitals.level();
        let announced = self.pet_soul().announced_level;
        if level <= announced {
            return false;
        }
        self.pet_soul().announced_level = level;
        let (zh, en) = crate::pet_life::level_name(level);
        self.pet_brain_note(
            if is_english() {
                format!("Your affection with the owner rose to Lv{level} \"{en}\"!")
            } else {
                format!("你和主人的好感升到了 Lv{level}「{zh}」！")
            },
            true,
        );
        true
    }

    fn pet_brain_report(&mut self, key: &str, cx: &mut Context<Self>) {
        let prefs = self.settings.display.pet.brain.clone();
        let slug = self.pet_slug();
        let look = self.pet_look();
        let asleep = self.pet.care.asleep;
        let idle = pet_senses::idle_secs();
        let owner = Some(if idle >= AWAY_AFTER_SECS {
            if is_english() { format!("away for {} min", idle / 60) } else { format!("离开了 {} 分钟", idle / 60) }
        } else if idle >= 90 {
            if is_english() { format!("idle for {} min", idle / 60) } else { format!("{} 分钟没动键鼠了", idle / 60) }
        } else {
            tr("正在用电脑").to_owned()
        });
        let window = self.pet.brain.reported_focus.clone().filter(|_| prefs.window);
        let soul = self.pet_soul().clone();
        let now = unix_now();
        let skill_stale = prefs.evolve && self.pet.skills.use_attachment(PetSkill::Evolution)
            && soul.skill_version < SKILL_VERSION;
        let mut evolution = None;
        let mut files = Vec::new();
        let mut installs_evolution = false;
        if skill_stale {
            if let Some(path) = Self::pet_skill_file() {
                files.push(path);
                installs_evolution = true;
                evolution = Some(pet_mind::evolution_brief(
                    &slug,
                    prefs.evolve_cap,
                    &soul.learned.iter().map(|action| action.name.clone()).collect::<Vec<_>>(),
                    true,
                    lang(),
                ));
            }
        } else if prefs.evolve
            && (self.pet.skills.evolution_installed()
                || self.pet.skills.use_attachment(PetSkill::Evolution) && soul.skill_version >= SKILL_VERSION)
            && self.pet.brain.urgent
            && prefs.evolutions_left(soul.evolutions_this_month(now)).is_none_or(|left| left > 0)
            && soul.announced_level > 0
            && self.pet.brain.inbox.iter().any(|(_, note)| note.contains("Lv"))
        {
            let left = prefs.evolutions_left(soul.evolutions_this_month(now));
            evolution = Some(match (left, is_english()) {
                (None, true) => "You may learn one new move now if you like (pet-evolution skill).".to_owned(),
                (None, false) => "如果你愿意，现在可以学一个新动作（用 pet-evolution 技能）。".to_owned(),
                (Some(left), true) => format!("You may learn one new move now if you like (pet-evolution skill, {left} left this month)."),
                (Some(left), false) => format!("如果你愿意，现在可以学一个新动作（用 pet-evolution 技能，本月还剩 {left} 次）。"),
            });
        }
        let glances = std::mem::take(&mut self.pet.brain.glances);
        let glances = if prefs.screenshot {
            glances
        } else {
            for (path, _) in glances {
                let _ = std::fs::remove_file(path);
            }
            Vec::new()
        };
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let addendum = (soul.contract < pet_mind::CONTRACT_VERSION).then(|| pet_mind::contract_addendum(lang()));
        // No habits yet but moves to give them: say so once, so she sets some.
        let habits_now = match crate::pet_rules::summary(&soul.rules, is_english()) {
            none if none.is_empty() && !soul.learned.is_empty() => tr("（还没有，给你会的动作配几条吧）").to_owned(),
            summary => summary,
        };
        let habits = (habits_now != soul.rules_told).then(|| habits_now.clone());
        let games_now = self.pet_games_catalog();
        let games = (!games_now.is_empty() && games_now != soul.games_told).then(|| games_now.clone());
        let games_skill_stale = self.pet.skills.use_attachment(PetSkill::Games)
            && soul.games_skill < crate::pet_games::SKILL_VERSION;
        let mut games_skill = None;
        if games_skill_stale && let Some(path) = Self::pet_games_skill_file() {
            files.push(path);
            games_skill = Some(crate::pet_games::skill_brief(&slug, is_english(), true));
        }
        let diary = {
            use chrono::Timelike;
            chrono::Local::now().hour() >= 21
                && soul.diary_asked != today
                && !soul.diary.iter().any(|entry| entry.date == today)
        };
        let brain = &mut self.pet.brain;
        let notes = std::mem::take(&mut brain.inbox);
        let dropped = std::mem::take(&mut brain.dropped);
        brain.urgent = false;
        let persona = std::mem::take(&mut brain.persona_dirty).then_some(()).and(soul.persona.as_ref());
        let mut text = pet_mind::report_message(
            &Report {
                time: now_label(),
                vitals: &soul.vitals,
                asleep,
                owner,
                window,
                notes: &notes,
                dropped,
                glances: glances.iter().map(|(_, caption)| caption.clone()).collect(),
                persona,
                evolution,
                addendum,
                diary,
                habits,
                games,
                games_skill: games_skill.clone(),
            },
            lang(),
        );
        if prefs.evolve {
            text.push_str("\n");
            text.push_str(&pet_mind::look_brief(&slug, &look, lang()));
        }
        {
            let soul = self.pet_soul();
            soul.contract = pet_mind::CONTRACT_VERSION;
            soul.rules_told = habits_now;
            soul.games_told = games_now;
            if games_skill.is_some() {
                soul.games_skill = crate::pet_games::SKILL_VERSION;
            }
            if diary {
                soul.diary_asked = today;
            }
        }
        files.extend(glances.into_iter().map(|(path, _)| path));
        if installs_evolution {
            self.pet_soul().skill_version = SKILL_VERSION;
        }
        if installs_evolution || games_skill.is_some() {
            self.persist(cx);
        }
        self.pet_brain_send(key, text, files, cx);
    }

    /// The owner asked the pet something from its quick-ask box: the brain
    /// answers in its own conversation. Returns false when it can't take the
    /// question right now (no brain yet, or it is busy thinking).
    pub(super) fn pet_brain_ask(&mut self, question: &str, cx: &mut Context<Self>) -> bool {
        self.pet_brain_ask_with(question, Vec::new(), cx)
    }

    /// Ask the brain something on the owner's behalf, with attachments.
    pub(super) fn pet_brain_ask_with(&mut self, question: &str, files: Vec<PathBuf>, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.pet_brain_idle() else { return false };
        self.pet.brain.asking = true;
        self.pet_brain_send(&key, pet_mind::ask_message(question, lang()), files, cx);
        true
    }

    /// Tell the brain something on the owner's behalf; its reply is read
    /// like any other. False when it can't take a message right now.
    pub(super) fn pet_brain_tell(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.pet_brain_idle() else { return false };
        self.pet_brain_send(&key, text, Vec::new(), cx);
        true
    }

    /// A game asks the brain something; false when it can't answer now.
    pub(super) fn pet_brain_game_ask(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.pet_brain_idle() else { return false };
        self.pet.brain.game_asking = true;
        self.pet_brain_send(&key, text, Vec::new(), cx);
        true
    }

    /// The games she can invite to, as the brain should hear them.
    fn pet_games_catalog(&self) -> String {
        let english = is_english();
        let soul = self.settings.display.pet.souls.get(&self.pet_slug());
        let games: Vec<(String, String, String)> = self
            .pet
            .games
            .catalog
            .iter()
            .map(|game| {
                let record = soul.and_then(|soul| soul.games.get(&game.id)).cloned().unwrap_or_default();
                (game.id.clone(), game.name(english).to_owned(), record.line(english))
            })
            .collect();
        crate::pet_games::catalog(&games, english)
    }

    /// The brain conversation, when it can take a message right now.
    fn pet_brain_idle(&self) -> Option<String> {
        if !self.pet_brain_ready() {
            return None;
        }
        let key = self.pet_brain_key()?.to_owned();
        let idle = self.sessions.get(&key).is_some_and(|session| {
            session.attached && !session.running && !session.submitting && !session.loading
        });
        (idle && self.pet.brain.waiting.is_none()).then_some(key)
    }

    /// The owner asks the pet to learn a pose now (Settings → moves).
    pub(super) fn pet_brain_teach(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(&(name, zh, en, prompt, frames)) = crate::pet_life::pose(name) else { return false };
        let Some(key) = self.pet_brain_idle() else { return false };
        let look = self.pet_look();
        let soul = self.pet_slug();
        let text = if is_english() {
            format!(
                "Your owner wants you to learn a new move \"{en}\": name it `{name}`, {frames} frames, drawing: {prompt}. Draw it on the look you wear now (slug `{look}`, reference: the first cell of $HERMES_HOME/pets/{look}/spritesheet.webp). Learn it now with the pet-evolution skill (this one doesn't count against any limit), record it in $HERMES_HOME/pets/{soul}/lite-shared.json (skill step 5), then include the learned field with \"look\": \"{look}\" and the same \"learned_at\" in your <pet> block, plus a rule or two in \"rules\" for when you do it by yourself."
            )
        } else {
            format!(
                "主人想让你学一个新动作「{zh}」：name 用 `{name}`，{frames} 帧，画面：{prompt}。照你现在穿的造型画（slug `{look}`，参考 $HERMES_HOME/pets/{look}/spritesheet.webp 的第一格）。请现在就按 pet-evolution 技能学（这次不占次数上限），学完按技能第 5 步记到 $HERMES_HOME/pets/{soul}/lite-shared.json，再在 <pet> 块里带上 learned 字段，加上 \"look\": \"{look}\" 和同一个 \"learned_at\"，再用 rules 字段给它配一两条自己做的时机。"
            )
        };
        self.pet_teach_sent(&look, name, if is_english() { en } else { zh });
        self.pet_brain_send(&key, text, Vec::new(), cx);
        self.pet_say(
            if is_english() { format!("Off to learn “{en}”~") } else { format!("我去学「{zh}」啦～") },
            None,
            BubbleKind::Info,
        );
        true
    }

    /// Reminders and diary entries a reply carries.
    fn pet_brain_extras(&mut self, reply: &pet_mind::Reply) {
        if let Some(request) = reply.outfit.clone() {
            self.pet_outfit_request_later(request);
        }
        if let Some(wanted) = reply.wear.clone()
            && !self.pet_wear(&wanted)
        {
            self.pet_brain_note(
                if is_english() { format!("There's no look called “{wanted}” yet") } else { format!("还没有叫「{wanted}」的造型") },
                false,
            );
        }
        if let Some((at, text)) = reply.remind.clone() {
            self.pet_soul().remind(crate::pet_life::Reminder { at, text });
        }
        if let Some(text) = reply.diary.clone() {
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            self.pet_soul().write_diary(today, text);
        }
        if !reply.rules.is_empty() && crate::pet_rules::apply(&mut self.pet_soul().rules, reply.rules.clone()) {
            // She already knows what she just wrote.
            let told = crate::pet_rules::summary(&self.pet_soul().rules, is_english());
            self.pet_soul().rules_told = told;
            self.pet.brain.dirty = true;
            self.pet.share.soon();
        }
        if let Some(feel) = reply.feel.clone() {
            self.pet_feel(feel);
        }
        if let Some(invite) = reply.game.clone() {
            self.pet_game_invite(invite, true);
        }
    }

    fn pet_brain_answered(&mut self, key: &str, payload: &Value, cx: &mut Context<Self>) {
        self.pet_soul().vitals.love(0.8);
        let answer = string(payload, "text");
        let reply = pet_mind::parse_reply(answer, unix_now());
        self.pet_brain_extras(&reply);
        if let Some(emote) = &reply.emote {
            self.pet_play_emote(emote);
        }
        let said = reply.say.or_else(|| pet_mind::gist(answer)).unwrap_or_else(|| tr("想好啦，点我看看～").to_owned());
        // The answer stays up until it is read; tapping it opens the full reply.
        self.pet_say(said, Some(key.to_owned()), BubbleKind::Answer);
        self.pet.view.pops += 1;
        self.pet.unread = true;
        self.schedule_save(cx);
        self.pet_repaint(cx);
    }

    /// Watch the brain conversation between turns: notice the owner chatting
    /// with the pet directly, and give up on a reply that never comes.
    fn pet_brain_read(&mut self, key: &str) {
        let Some(session) = self.sessions.get(key) else { return };
        let busy = session.running || session.submitting;
        let failed = session.error.is_some() || session.turn_error.is_some();
        let brain = &mut self.pet.brain;
        if busy {
            if brain.waiting.is_none() {
                brain.owner_turn = true;
                brain.waiting = Some(Waiting { since: Instant::now() });
            }
            return;
        }
        // A turn drawing several moves gets a few more minutes per extra move.
        let limit = REPLY_TIMEOUT + Duration::from_secs(180) * brain.teaching.len().saturating_sub(1) as u32;
        if brain.waiting.as_ref().is_some_and(|waiting| waiting.since.elapsed() > limit || failed) {
            brain.waiting = None;
            brain.owner_turn = false;
            // A drawing that errored or never answered counts as a failure.
            self.pet_teach_settled(&[]);
        }
    }

    /// A turn in the brain conversation finished: act on its `<pet>` block.
    /// Read from the completion event itself, since the session's rows are
    /// refreshed from history right after.
    pub(super) fn pet_brain_complete(&mut self, key: &str, payload: &Value, cx: &mut Context<Self>) {
        if self.pet_brain_key() != Some(key) {
            return;
        }
        // Whatever was being drawn is finished (learned) or failed.
        let learned: Vec<String> = pet_mind::parse_reply(string(payload, "text"), unix_now()).learned.into_iter().map(|action| action.name).collect();
        self.pet_teach_settled(&learned);
        let owner_turn = std::mem::take(&mut self.pet.brain.owner_turn) || self.pet.brain.waiting.is_none();
        let asked = std::mem::take(&mut self.pet.brain.asking);
        let game_asked = std::mem::take(&mut self.pet.brain.game_asking);
        self.pet.brain.waiting = None;
        if game_asked {
            let answer = string(payload, "text");
            let reply = pet_mind::parse_reply(answer, unix_now());
            let fallback = || {
                let plain = answer.trim();
                (!plain.is_empty() && !plain.contains("<pet>")).then(|| Value::from(plain.chars().take(2000).collect::<String>()))
            };
            self.pet_game_answer(reply.game_reply.clone().or_else(|| reply.say.clone().map(Value::from)).or_else(fallback));
            if let Some(emote) = &reply.emote {
                self.pet_play_emote(emote);
            }
            if reply.game_reply.is_some()
                && let Some(say) = reply.say
            {
                self.pet_say(say, None, BubbleKind::Info);
            }
            self.pet_repaint(cx);
            return;
        }
        if asked {
            self.pet_brain_answered(key, payload, cx);
            return;
        }
        if owner_turn {
            // The owner talked to the pet directly.
            self.pet_soul().vitals.love(0.6);
        }
        let answer = string(payload, "text");
        if answer.trim().is_empty() {
            return;
        }
        self.pet_brain_title(key, cx);
        let reply = pet_mind::parse_reply(answer, unix_now());
        if owner_turn && !reply.structured {
            self.schedule_save(cx);
            return;
        }
        if let Some(mood) = reply.mood {
            self.pet_soul().vitals.nudge_mood(mood);
        }
        self.pet_brain_extras(&reply);
        for learned in reply.learned.clone() {
            self.pet_learn(learned, cx);
        }
        if let Some(emote) = &reply.emote {
            self.pet_play_emote(emote);
        }
        if let Some(say) = reply.say {
            // Tapping what the pet said opens its conversation, to answer it.
            self.pet_say(say, Some(key.to_owned()), BubbleKind::Info);
            self.pet.view.pops += 1;
        }
        self.schedule_save(cx);
        self.pet_repaint(cx);
    }

    // ---------------------------------------------------------------------
    // Senses
    // ---------------------------------------------------------------------

    fn pet_brain_senses(&mut self, cx: &mut Context<Self>) {
        let prefs = self.settings.display.pet.brain.clone();
        let now = Instant::now();
        // Leaving and coming back.
        let idle = pet_senses::idle_secs();
        if idle >= AWAY_AFTER_SECS {
            self.pet.brain.away_since.get_or_insert(now - Duration::from_secs(idle));
        } else if idle < 5
            && let Some(since) = self.pet.brain.away_since.take()
        {
            let minutes = since.elapsed().as_secs() / 60;
            self.pet_brain_note(
                if is_english() {
                    format!("The owner is back after about {minutes} min away")
                } else {
                    format!("主人回来了（离开了约 {minutes} 分钟）")
                },
                true,
            );
        }
        if !prefs.window {
            return;
        }
        let focus = pet_senses::focus().filter(|focus| !focus.title.is_empty() || !focus.app.is_empty());
        let own = focus.as_ref().is_some_and(|focus| focus.app.to_lowercase().contains("hermes-desktop-lite"));
        let private = focus.as_ref().is_some_and(Focus::private);
        if focus != self.pet.brain.focus {
            self.pet.brain.focus = focus.clone();
            self.pet.brain.focus_since = Some(now);
            let (low, high) = prefs.glance_pace.settle_secs();
            let brain = &mut self.pet.brain;
            brain.settle = Duration::from_secs(low + (brain.rng.next() * (high - low) as f64) as u64);
        }
        let Some(focus) = focus.filter(|_| !own && !private) else { return };
        let held = self.pet.brain.focus_since.map_or(Duration::ZERO, |since| since.elapsed());
        let describe = focus.describe();
        if held >= WINDOW_SETTLE && self.pet.brain.reported_focus.as_deref() != Some(describe.as_str()) {
            self.pet.brain.reported_focus = Some(describe.clone());
            self.pet_brain_note(
                if is_english() { format!("The owner switched to {describe}") } else { format!("主人切到了「{describe}」") },
                false,
            );
        }
        self.pet_brain_glance(&focus, describe, held, idle, now, cx);
    }

    /// Decide whether to glance at the screen now. Two triggers, both
    /// randomised so the pet never looks on a metronome: a while after the
    /// owner settles on a new window, and the odd peek during a long stretch
    /// on the same one. Glances wait in a small buffer and ride along with
    /// the next report; a screen that barely changed since the last glance
    /// is dropped.
    fn pet_brain_glance(&mut self, focus: &Focus, describe: String, held: Duration, idle: u64, now: Instant, cx: &mut Context<Self>) {
        let pace = self.settings.display.pet.brain.glance_pace;
        let brain = &mut self.pet.brain;
        if !self.settings.display.pet.brain.screenshot || brain.glancing || focus.fullscreen || idle >= 60 {
            return;
        }
        if brain.last_glance.is_some_and(|at| now.duration_since(at) < MIN_GLANCE_GAP) {
            return;
        }
        let settled = brain.glanced_focus.as_deref() != Some(describe.as_str()) && held >= brain.settle;
        let peek = brain.next_peek.is_some_and(|at| now >= at);
        if !settled && !peek {
            if brain.next_peek.is_none() {
                let (low, high) = pace.peek_minutes();
                brain.next_peek = Some(now + Duration::from_secs(60 * low + (brain.rng.next() * (60 * (high - low)) as f64) as u64));
            }
            return;
        }
        let (low, high) = pace.peek_minutes();
        brain.next_peek = Some(now + Duration::from_secs(60 * low + (brain.rng.next() * (60 * (high - low)) as f64) as u64));
        brain.glancing = true;
        brain.glanced_focus = Some(describe.clone());
        let caption = format!("{} · {describe}", now_label());
        let epoch = self.pet.connection_epoch;
        let task = cx.background_executor().spawn(async move { pet_senses::screenshot(GLANCE_SIDE) });
        cx.spawn(async move |view, cx| {
            let shot = task.await;
            let _ = view.update(cx, |this, _| {
                if this.pet.connection_epoch != epoch {
                    if let Ok((path, _)) = shot {
                        let _ = std::fs::remove_file(path);
                    }
                    return;
                }
                let brain = &mut this.pet.brain;
                brain.glancing = false;
                brain.last_glance = Some(Instant::now());
                let Ok((path, fingerprint)) = shot else { return };
                if brain.last_fingerprint.is_some_and(|last| pet_senses::difference(last, fingerprint) <= SAME_SCREEN_BITS) {
                    // Nothing new to see.
                    let _ = std::fs::remove_file(path);
                    return;
                }
                brain.last_fingerprint = Some(fingerprint);
                if brain.glances.len() >= GLANCES_PER_REPORT {
                    let (old, _) = brain.glances.remove(0);
                    let _ = std::fs::remove_file(old);
                }
                brain.glances.push((path, caption));
            });
        })
        .detach();
    }

    // ---------------------------------------------------------------------
    // Learned moves
    // ---------------------------------------------------------------------

    /// The look on screen (an outfit's own slug, or the soul's).
    pub(super) fn pet_look(&self) -> String {
        if self.pet.meta.slug.is_empty() { self.pet_slug() } else { self.pet.meta.slug.clone() }
    }

    /// Which look a learned move was drawn for (older moves: the original).
    fn pet_move_look(&self, action: &LearnedAction) -> String {
        if action.look.is_empty() { self.pet_slug() } else { action.look.clone() }
    }

    /// The cache file for one drawing; `name@` without a version names all of
    /// that move's drawings (for clearing out older ones).
    fn pet_move_file(&self, look: &str, name: &str, at: i64) -> String {
        format!("{}{at}.png", self.pet_move_stem(look, name))
    }

    fn pet_move_stem(&self, look: &str, name: &str) -> String {
        if look == self.pet_slug() { format!("{name}@") } else { format!("{look}__{name}@") }
    }

    fn pet_learn(&mut self, mut action: LearnedAction, cx: &mut Context<Self>) {
        if action.look.is_empty() {
            // Drawn on whatever she wears now.
            action.look = self.pet_look();
        }
        let key = move_key(&action.look, &action.name);
        self.pet_soul().teach_log.remove(&key);
        let slug = self.pet_slug();
        self.pet_note_pets_root(&action.image);
        self.pet_soul().learn(action.clone());
        self.persist(cx);
        self.pet_share_sync(cx);
        self.pet_fetch_move(slug, action, true, cx);
    }

    /// Moves already downloaded on this device load from disk at start.
    fn pet_load_cached_moves(&mut self) {
        let slug = self.pet_slug();
        let Some(dir) = self.pet_cache_dir("pet-moves").map(|dir| dir.join(&slug)) else { return };
        let learned = self.settings.display.pet.souls.get(&slug).map(|soul| soul.learned.clone()).unwrap_or_default();
        for action in learned {
            let look = self.pet_move_look(&action);
            let key = drawing_key(&look, &action.name, action.learned_at);
            if self.pet.brain.moves.contains_key(&key) {
                continue;
            }
            let file = dir.join(self.pet_move_file(&look, &action.name, action.learned_at));
            // The drawings 小可酱 ships with need no download.
            let bytes = std::fs::read(&file)
                .ok()
                .or_else(|| crate::pet_bundle::drawing(&look, &action.name, action.learned_at).map(<[u8]>::to_vec));
            if let Some(bytes) = bytes {
                self.pet.brain.moves.insert(key, Arc::new(bytes));
            }
        }
    }

    /// Missing moves (learned elsewhere, or cache cleared) are downloaded,
    /// and moves the current look hasn't got yet are queued for a redraw.
    pub(super) fn pet_sync_moves(&mut self, cx: &mut Context<Self>) {
        self.pet_load_cached_moves();
        if !self.pet.brain.moves.is_empty() {
            self.pet_redecode(cx);
        }
        let slug = self.pet_slug();
        let learned = self.settings.display.pet.souls.get(&slug).map(|soul| soul.learned.clone()).unwrap_or_default();
        for action in &learned {
            // A couple at a time: each is a large image, and a burst of them
            // chokes a slow link. Each finished one starts the next.
            if self.pet.brain.fetching.len() >= FETCH_AT_ONCE {
                break;
            }
            let key = drawing_key(&self.pet_move_look(action), &action.name, action.learned_at);
            if !self.pet.brain.moves.contains_key(&key) && !self.pet.brain.fetching.contains(&key) {
                self.pet_fetch_move(slug.clone(), action.clone(), false, cx);
            }
        }
        self.pet_queue_redraws();
    }

    /// Every move she knows should exist for the look she's wearing: queue
    /// the missing ones to be redrawn on this look (from the old drawing).
    pub(super) fn pet_queue_redraws(&mut self) {
        let look = self.pet_look();
        let learned = self
            .settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .map(|soul| soul.learned.clone())
            .unwrap_or_default();
        for action in &learned {
            let drawn = learned
                .iter()
                .any(|other| other.name == action.name && self.pet_move_look(other) == look);
            if !drawn {
                self.pet_want_redraw(action.clone(), &look);
            }
        }
    }

    fn pet_fetch_move(&mut self, slug: String, action: LearnedAction, show: bool, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else { return };
        let look = self.pet_move_look(&action);
        let key = drawing_key(&look, &action.name, action.learned_at);
        let file = self.pet_move_file(&look, &action.name, action.learned_at);
        let stem = self.pet_move_stem(&look, &action.name);
        let current = move_key(&look, &action.name);
        self.pet.brain.fetching.insert(key.clone());
        let path = action.image.clone();
        let epoch = self.pet.connection_epoch;
        let dir = self.pet_cache_dir("pet-moves").map(|dir| dir.join(&slug));
        // No session: with one, the gateway resolves the path inside that
        // session's workspace sandbox, where the pet's folder isn't.
        // A stalled download must not hold its slot (and every one queued
        // behind it) forever: give up after a while, the next sync retries.
        let job = self.runtime.spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(90), gateway.image_data_url(&path, "", PET_PROFILE))
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("timed out")))
        });
        cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |this, cx| {
                if this.pet.connection_epoch != epoch {
                    return;
                }
                this.pet.brain.fetching.remove(&key);
                let bytes = match result {
                    Ok(Ok(url)) => crate::pet::data_uri_bytes(&url).ok_or_else(|| "bad data URL".to_owned()),
                    Ok(Err(error)) => Err(format!("{error:#}")),
                    Err(error) => Err(error.to_string()),
                };
                let bytes = match bytes {
                    Ok(bytes) => bytes,
                    // Quietly: the next sync tries again, and a banner here only
                    // shoves the page around.
                    Err(_) => return,
                };
                if let Some(dir) = dir {
                    let _ = std::fs::create_dir_all(&dir);
                    // Older drawings of this move go (and pre-versioning copies).
                    let legacy = format!("{}.png", stem.trim_end_matches('@'));
                    if let Ok(entries) = std::fs::read_dir(&dir) {
                        for entry in entries.flatten() {
                            let old = entry.file_name().to_string_lossy().into_owned();
                            if old != file && (old.starts_with(&stem) || old == legacy) {
                                let _ = std::fs::remove_file(entry.path());
                            }
                        }
                    }
                    let _ = std::fs::write(dir.join(&file), &bytes);
                }
                if this.pet_slug() != slug {
                    return;
                }
                let older = format!("{current}@");
                this.pet.brain.moves.retain(|held, _| !held.starts_with(&older));
                this.pet.brain.moves.insert(key, Arc::new(bytes));
                this.pet_sync_moves(cx);
                if this.pet_look() == look {
                    this.pet_redecode(cx);
                    // Just learned: show it off. Catching up on old drawings: quietly.
                    if show {
                        this.pet.care.queued_emote = Some(action.name.clone());
                    }
                }
            });
        })
        .detach();
    }

    /// The learned moves to append to the sheet, drawn for the look on
    /// screen: `(name, bytes, frames)`. Moves not yet drawn for this look are
    /// left out (her own built-in rows stand in) rather than showing her in
    /// other clothes.
    pub(super) fn pet_move_strips(&self) -> Vec<(String, Arc<Vec<u8>>, u32)> {
        let Some(soul) = self.settings.display.pet.souls.get(&self.pet_slug()) else { return Vec::new() };
        let look = self.pet_look();
        soul.learned
            .iter()
            .filter(|action| self.pet_move_look(action) == look)
            .filter_map(|action| {
                let bytes = self.pet.brain.moves.get(&drawing_key(&look, &action.name, action.learned_at))?.clone();
                Some((action.name.clone(), bytes, action.frames))
            })
            .collect()
    }

    /// Open the pet's own conversation (to chat, change its model, or see
    /// what it was told).
    pub(super) fn pet_open_brain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.pet_brain_key().map(str::to_owned) else {
            self.pet_say(tr("我的小脑袋还在启动中～").to_owned(), None, BubbleKind::Info);
            return;
        };
        window.activate_window();
        let name = self
            .settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .and_then(|soul| soul.persona.as_ref())
            .map(|persona| persona.name.clone())
            .unwrap_or_default();
        self.close_settings(window, cx);
        if let Some(summary) = crate::session::Summary::from_wire(&json!({
            "id": key, "profile": PET_PROFILE, "title": format!("🐾 {name}"),
        })) {
            self.open_session(&summary, true, window, cx);
        }
    }

    /// Forget the conversation and grow a fresh brain (the persona, needs,
    /// memories in the profile and learned moves stay).
    pub(super) fn pet_reset_brain(&mut self, cx: &mut Context<Self>) {
        let soul = self.pet_soul();
        soul.brain_session = None;
        soul.brain_born = false;
        soul.skill_version = 0;
        self.pet.brain.waiting = None;
        self.pet.brain.owner_turn = false;
        self.persist(cx);
        cx.notify();
    }
}

impl Desktop {
    /// Desktop play used a pose she doesn't have yet: learn it soon (once).
    pub(super) fn pet_want_pose(&mut self, name: &str) {
        let prefs = &self.settings.display.pet.brain;
        if !prefs.enabled || !prefs.evolve || !self.pet_share_ready() || crate::pet_life::pose(name).is_none() {
            return;
        }
        let look = self.pet_look();
        let queued = self.pet.brain.poses.iter().any(|wanted| wanted.target() == (look.as_str(), name));
        if self.pet_knows_move(name) || queued || !self.pet_teach_free(&look, name) {
            return;
        }
        self.pet.brain.poses.push_back(Wanted::Pose { name: name.to_owned(), look, manual: false });
    }

    /// A move drawn before it carried its guide line (sitting, pushing,
    /// peeking, climbing, hanging) can't line up with a window edge: learn it once more.
    pub(super) fn pet_want_reseat(&mut self, name: &str) {
        let Some(since) = drawn_since(name) else { return };
        let look = self.pet_look();
        let Some(soul) = self.settings.display.pet.souls.get(&self.pet_slug()) else { return };
        let stale = soul.learned.iter()
            .find(|action| action.name == name && action.learned_at < since && self.pet_move_look(action) == look)
            .cloned();
        if let Some(action) = stale {
            self.pet_want_redraw(action, &look);
        }
    }

    fn pet_knows_move(&self, name: &str) -> bool {
        self.settings.display.pet.souls.get(&self.pet_slug())
            .is_some_and(|soul| soul.learned.iter().any(|action| action.name == name))
    }

    fn pet_wanted_move_needed(&self, wanted: &Wanted) -> bool {
        let (look, name) = wanted.target();
        match wanted {
            Wanted::Pose { manual, .. } => self.pet_look() == look && (*manual || !self.pet_knows_move(name)),
            Wanted::Redraw { manual, .. } => {
                self.settings.display.pet.souls.get(&self.pet_slug()).is_some_and(|soul| {
                    (look == self.pet_slug() || soul.outfits.iter().any(|outfit| outfit.slug == look))
                        && (*manual || !soul.learned.iter().any(|action| {
                            action.name == name && self.pet_move_look(action) == look
                                && drawn_since(name).is_none_or(|since| action.learned_at >= since)
                        }))
                })
            }
        }
    }

    /// Teach the next wanted pose when the brain is idle. Redraws for one
    /// look go together in a single message: she draws them all in one turn.
    fn pet_teach_wanted(&mut self, cx: &mut Context<Self>) {
        if self.pet.brain.poses.is_empty() || self.pet_brain_idle().is_none() || !self.pet_share_for_teaching(cx) {
            return;
        }
        let mut poses = std::mem::take(&mut self.pet.brain.poses);
        poses.retain(|wanted| self.pet_wanted_move_needed(wanted));
        self.pet.brain.poses = poses;
        let Some(wanted) = self.pet.brain.poses.front().cloned() else { return };
        match wanted {
            Wanted::Pose { name, .. } => {
                if self.pet_brain_teach(&name, cx) {
                    self.pet.brain.poses.pop_front();
                }
            }
            Wanted::Redraw { look, .. } => {
                let batch: Vec<LearnedAction> = self
                    .pet
                    .brain
                    .poses
                    .iter()
                    .filter_map(|wanted| match wanted {
                        Wanted::Redraw { action, look: wanted, .. } if *wanted == look => Some(action.clone()),
                        _ => None,
                    })
                    .take(REDRAW_BATCH)
                    .collect();
                if self.pet_brain_redraw(&batch, &look, cx) {
                    let sent: Vec<&str> = batch.iter().map(|action| action.name.as_str()).collect();
                    self.pet
                        .brain
                        .poses
                        .retain(|wanted| !matches!(wanted, Wanted::Redraw { action, look: wanted, .. } if *wanted == look && sent.contains(&action.name.as_str())));
                }
            }
        }
    }

    /// A move she knows isn't drawn for this look yet: redraw it (once).
    pub(super) fn pet_want_redraw(&mut self, action: LearnedAction, look: &str) {
        let prefs = &self.settings.display.pet.brain;
        if !prefs.enabled || !prefs.evolve || !self.pet_share_ready() {
            return;
        }
        let queued = self.pet.brain.poses.iter().any(|wanted| {
            matches!(wanted, Wanted::Redraw { .. }) && wanted.target() == (look, action.name.as_str())
        });
        if queued || !self.pet_teach_free(look, &action.name) {
            return;
        }
        self.pet.brain.poses.push_back(Wanted::Redraw { action, look: look.to_owned(), manual: false });
    }

    /// Every look of this pet should know every move she knows, drawn with
    /// its guide line where the move has one: queue what's missing or was
    /// drawn before guide lines existed, for each look (worn or not). Each
    /// is redrawn from her newest drawing of that move.
    pub(super) fn pet_queue_all_looks(&mut self) {
        let slug = self.pet_slug();
        let Some(soul) = self.settings.display.pet.souls.get(&slug) else { return };
        let mut looks = vec![slug.clone()];
        looks.extend(soul.outfits.iter().map(|outfit| outfit.slug.clone()));
        let learned = soul.learned.clone();
        let mut newest: BTreeMap<String, LearnedAction> = BTreeMap::new();
        for action in &learned {
            if newest.get(&action.name).is_none_or(|known| known.learned_at < action.learned_at) {
                newest.insert(action.name.clone(), action.clone());
            }
        }
        for look in looks {
            for (name, template) in &newest {
                let mine = learned
                    .iter()
                    .filter(|action| action.name == *name && self.pet_move_look(action) == look)
                    .map(|action| action.learned_at)
                    .max();
                let stale = match (mine, drawn_since(name)) {
                    (None, _) => true,
                    (Some(at), Some(since)) => at < since,
                    (Some(_), None) => false,
                };
                if stale {
                    self.pet_want_redraw(template.clone(), &look);
                }
            }
        }
    }

    /// The owner asks for one move to be drawn again for the look on screen
    /// (Settings → right-click a move). The template is that move as drawn
    /// for another look when there is one, since this look's came out wrong.
    pub(super) fn pet_redraw_now(&mut self, name: &str, cx: &mut Context<Self>) {
        let look = self.pet_look();
        let learned = self.settings.display.pet.souls.get(&self.pet_slug()).map(|soul| soul.learned.clone()).unwrap_or_default();
        let newest = |others: bool| {
            learned
                .iter()
                .filter(|action| action.name == name && (self.pet_move_look(action) != look) == others)
                .max_by_key(|action| action.learned_at)
                .cloned()
        };
        let Some(template) = newest(true).or_else(|| newest(false)) else { return };
        let label = template.label.clone();
        let started = self.pet_brain_redraw(std::slice::from_ref(&template), &look, cx);
        if !started {
            self.pet.brain.poses.retain(|wanted| wanted.target() != (look.as_str(), name));
            self.pet.brain.poses.push_front(Wanted::Redraw { action: template, look, manual: true });
        }
        self.pet_say(
            if is_english() { format!("OK, I'll redraw “{label}”~") } else { format!("好，我重画「{label}」～") },
            None,
            BubbleKind::Info,
        );
    }

    fn pet_brain_redraw(&mut self, actions: &[LearnedAction], look: &str, cx: &mut Context<Self>) -> bool {
        let soul = self.pet_slug();
        if actions.is_empty() {
            return false;
        }
        let Some(key) = self.pet_brain_idle() else { return false };
        for action in actions {
            self.pet_teach_sent(look, &action.name, &action.label);
        }
        let list = actions
            .iter()
            .map(|action| {
                let (name, label, frames, image) = (&action.name, &action.label, action.frames, &action.image);
                // Moves the client places a particular way (some by a guide
                // line) must be drawn exactly as described.
                let guide = drawn_since(name)
                    .and(crate::pet_life::pose(name))
                    .map(|pose| {
                        if is_english() {
                            format!(" Draw it exactly as described: {}. Where the old drawing doesn't match this description, follow the description.", pose.3)
                        } else {
                            format!(" 必须严格按这段描述画：{}。旧版和这段描述不一致的地方，以描述为准。", pose.3)
                        }
                    })
                    .unwrap_or_default();
                if is_english() {
                    format!("- \"{label}\": name `{name}`, {frames} frames, old drawing {image}, save as pets/{look}/actions/{name}.png.{guide}")
                } else {
                    format!("- 「{label}」：name `{name}`，{frames} 帧，旧版动作图 {image}，存成 pets/{look}/actions/{name}.png。{guide}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = if is_english() {
            format!(
                "Your look `{look}` needs these moves you already know (missing, or drawn before they had guide lines). Redraw them for this look, each with the same motion as its old drawing but the body as you look now (reference: the first cell of $HERMES_HOME/pets/{look}/spritesheet.webp; crop it once and reuse it):\n{list}\nUse the pet-evolution skill for each; you may run the image generations in parallel. When done, put every finished move in one <pet> block as a list: \"learned\": [{{...}}, {{...}}], each with \"look\": \"{look}\" and its \"learned_at\", after recording each in $HERMES_HOME/pets/{soul}/lite-shared.json (skill step 5); leave out any that failed. This doesn't count against any limit and needs no announcement."
            )
        } else {
            format!(
                "你的造型 `{look}` 还缺下面这些你已经会的动作（或者是在有辅助线之前画的）。请为这套造型重画，每个动作和旧版一样，身体照你现在的样子画（参考 $HERMES_HOME/pets/{look}/spritesheet.webp 的第一格，裁一次参考图就能反复用）：\n{list}\n每个都按 pet-evolution 技能做，生图可以并行。全部做完后在一个 <pet> 块里用列表报告：\"learned\": [{{...}}, {{...}}]，每项都带上 \"look\": \"{look}\" 和它的 \"learned_at\"，并且每个都按技能第 5 步记到 $HERMES_HOME/pets/{soul}/lite-shared.json；没画成的就不要写进去。这次不占次数上限，也不用跟主人说。"
            )
        };
        self.pet_brain_send(&key, text, Vec::new(), cx);
        true
    }
}

impl Desktop {
    /// A move being drawn now, or waiting its turn, for the look on screen.
    pub(super) fn pet_move_pending(&self, name: &str) -> bool {
        let look = self.pet_look();
        let brain = &self.pet.brain;
        brain.teaching.iter().any(|(_, teaching, _)| teaching == name)
            || self.pet_teach_waiting(&look, name)
            || brain.fetching.iter().any(|key| key.starts_with(&format!("{}@", move_key(&look, name))))
            || brain.poses.iter().any(|wanted| wanted.target() == (look.as_str(), name))
    }
}

impl Desktop {
    /// The owner asked to teach a pose: now if the brain is free, else
    /// queued right after what it is doing.
    pub(super) fn pet_teach_now_or_later(&mut self, name: &str, cx: &mut Context<Self>) {
        // Asked by hand: start over, whatever happened before.
        if !self.pet_share_ready() {
            return;
        }
        let look = self.pet_look();
        let key = move_key(&look, name);
        self.pet_soul().teach_log.remove(&key);
        if self.pet_brain_teach(name, cx) {
            return;
        }
        let brain = &mut self.pet.brain;
        brain.poses.retain(|wanted| wanted.target() != (look.as_str(), name));
        brain.poses.push_front(Wanted::Pose { name: name.to_owned(), look, manual: true });
        let line = if is_english() { "Queued — I'll learn it right after this~" } else { "排上队啦，忙完这个就学～" };
        self.pet_say(line.to_owned(), None, BubbleKind::Info);
    }
}

/// A drawing request is considered in progress this long; after a failure
/// it is retried no sooner than this either.
const TEACH_WAIT: i64 = 15 * 60;
/// Automatic attempts per move and look before giving up (until asked again).
const TEACH_TRIES: u32 = 3;
/// Moves redrawn for a new look in one message.
const REDRAW_BATCH: usize = 8;

impl Desktop {
    /// Whether a move may be (auto-)requested for a look now: not asked in
    /// the last while (it may still be drawing, even across a restart), and
    /// not given up on.
    fn pet_teach_free(&self, look: &str, name: &str) -> bool {
        let Some(soul) = self.settings.display.pet.souls.get(&self.pet_slug()) else { return true };
        match soul.teach_log.get(&move_key(look, name)) {
            None => true,
            Some(log) => log.failures < TEACH_TRIES && unix_now() - log.asked >= TEACH_WAIT,
        }
    }

    /// Asked recently and not failed since: still being drawn.
    fn pet_teach_waiting(&self, look: &str, name: &str) -> bool {
        self.settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .and_then(|soul| soul.teach_log.get(&move_key(look, name)))
            .is_some_and(|log| log.failures < TEACH_TRIES && unix_now() - log.asked < TEACH_WAIT && log.asked > log.failed_at())
    }

    /// Tried several times without success: the owner can retry by hand.
    pub(super) fn pet_teach_gave_up(&self, name: &str) -> bool {
        let look = self.pet_look();
        self.settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .and_then(|soul| soul.teach_log.get(&move_key(&look, name)))
            .is_some_and(|log| log.failures >= TEACH_TRIES)
    }

    fn pet_teach_sent(&mut self, look: &str, name: &str, label: &str) {
        let key = move_key(look, name);
        let now = unix_now();
        let log = self.pet_soul().teach_log.entry(key.clone()).or_default();
        log.asked = now;
        self.pet.brain.teaching.retain(|(teaching, ..)| *teaching != key);
        self.pet.brain.teaching.push((key, name.to_owned(), label.to_owned()));
        self.schedule_save_later();
    }

    /// The drawing turn ended: each move it asked for was learned (the reply
    /// named it) or failed.
    fn pet_teach_settled(&mut self, learned: &[String]) {
        let teaching = std::mem::take(&mut self.pet.brain.teaching);
        if teaching.is_empty() {
            return;
        }
        let now = unix_now();
        let (mut missed, mut gave_up) = (Vec::new(), false);
        for (key, name, label) in teaching {
            if learned.contains(&name) {
                self.pet_soul().teach_log.remove(&key);
                continue;
            }
            let log = self.pet_soul().teach_log.entry(key).or_default();
            log.failures += 1;
            log.failed = now;
            gave_up |= log.failures >= TEACH_TRIES;
            missed.push(label);
        }
        if missed.is_empty() {
            return;
        }
        let labels = missed.join(if is_english() { "”, “" } else { "」「" });
        let line = match (gave_up, is_english()) {
            (false, false) => format!("「{labels}」没学会，过会儿再试～"),
            (false, true) => format!("Didn't manage “{labels}”; I'll try again later~"),
            (true, false) => format!("「{labels}」试了几次都没学会……去设置里点它可以再试"),
            (true, true) => format!("Couldn't learn “{labels}” after a few tries… tap it in Settings to retry"),
        };
        self.pet_say(line, None, BubbleKind::Info);
        self.schedule_save_later();
    }

    /// Settings → a move that failed: try again from scratch.
    pub(super) fn pet_teach_retry(&mut self, name: &str, cx: &mut Context<Self>) {
        let look = self.pet_look();
        self.pet_soul().teach_log.remove(&move_key(&look, name));
        if crate::pet_life::pose(name).is_some()
            && !self
                .settings
                .display
                .pet
                .souls
                .get(&self.pet_slug())
                .is_some_and(|soul| soul.learned.iter().any(|action| action.name == name))
        {
            self.pet_teach_now_or_later(name, cx);
            return;
        }
        // A known move missing on this look: redraw it.
        let action = self
            .settings
            .display
            .pet
            .souls
            .get(&self.pet_slug())
            .and_then(|soul| soul.learned.iter().find(|action| action.name == name).cloned());
        if let Some(action) = action {
            self.pet_want_redraw(action, &look);
        }
    }

    fn schedule_save_later(&mut self) {
        self.pet.brain.dirty = true;
    }
}
