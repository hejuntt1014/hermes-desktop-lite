//! Agents (Bot Chat) and group chats, over the official gateway's
//! `profiles.*` and `groups.*` RPCs.
//!
//! An agent is a profile. Its one long-running conversation is the session
//! titled exactly "Bot Chat" on that profile (the gateway's title index makes
//! that a registry, and `profiles.list` reports it as `canonical_session`).
//! A profile whose `profile.yaml` carries `ui_meta["hermes-bots"]` is what
//! turns on the gateway's agent-to-agent messaging, so Lite writes that block
//! when someone first opens or creates an agent.
//!
//! The mention rules and the identification note follow the official desktop's
//! Bot Mode plugin (MIT, © 2026 Nous Research; see THIRD_PARTY_NOTICES.md), so
//! an agent reads the same note from either client.

use crate::i18n::text as tr;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use base64::Engine as _;
use gpui::{AppContext as _, Context, RenderImage, SharedString, Task, Window};
use serde_json::{Map, Value, json};

use crate::session::{Summary, string};

use super::{Call, Desktop, rpc_error};

pub(super) const BOT_CHAT_TITLE: &str = "Bot Chat";
const META_KEY: &str = "hermes-bots";
pub(super) const MIN_MEMBERS: usize = 2;
pub(super) const MAX_MEMBERS: usize = 6;
const LOG_PAGE: u64 = 200;
const AVATAR_SIZE: u32 = 96;

/// Swatches for an agent without a picture; also offered in the editor.
pub(super) const COLORS: [u32; 8] = [
    0x3e7bd6, 0x3e8e83, 0x8a5cc2, 0xc2603e, 0xb08a1c, 0xc24a7a, 0x4a6b8a, 0x5c8a3e,
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Agent {
    pub name: String,
    pub title: String,
    pub description: String,
    pub display_name: String,
    pub color: Option<u32>,
    /// The profile carries `ui_meta["hermes-bots"]`.
    pub enlisted: bool,
    pub hidden: bool,
    pub is_default: bool,
    pub has_avatar: bool,
    pub model: String,
    pub provider: String,
    /// The Bot Chat's registry id and its live compression tip.
    pub chat: Option<String>,
    pub chat_tip: Option<String>,
    pub preview: String,
    pub last_active: f64,
    pub previous_names: Vec<String>,
    pub working: bool,
    meta: Map<String, Value>,
    meta_revision: Option<u64>,
}

impl Agent {
    pub fn from_wire(row: &Value, now: f64) -> Option<Self> {
        let name = string(row, "name").trim();
        if name.is_empty() {
            return None;
        }
        let meta = row["ui_meta"][META_KEY].as_object().cloned();
        let enlisted = meta.is_some();
        let meta = meta.unwrap_or_default();
        let text = |key: &str| {
            meta.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned()
        };
        let display_name = string(row, "display_name").trim().to_owned();
        let title = Some(text("title"))
            .filter(|title| !title.is_empty())
            .or_else(|| Some(display_name.clone()).filter(|title| !title.is_empty()))
            .unwrap_or_else(|| {
                if row["is_default"] == true && name == "default" {
                    "Hermes".to_owned()
                } else {
                    name.to_owned()
                }
            });
        let description = Some(text("description"))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| string(row, "description").trim().to_owned());
        let canonical = &row["canonical_session"];
        let chat = Some(string(canonical, "id").to_owned()).filter(|id| !id.is_empty());
        let chat_tip =
            Some(string(canonical, "resolved_id").to_owned()).filter(|id| !id.is_empty());
        let (preview, last_active) = if chat.is_some() {
            (
                string(canonical, "preview").to_owned(),
                canonical["last_active"].as_f64().unwrap_or_default(),
            )
        } else {
            (String::new(), 0.)
        };
        let worker_active = row["worker_session"]["last_active"]
            .as_f64()
            .unwrap_or_default();
        Some(Self {
            name: name.to_owned(),
            title,
            description,
            display_name,
            color: meta
                .get("color")
                .and_then(Value::as_str)
                .and_then(parse_color),
            enlisted,
            hidden: meta.get("hidden") == Some(&Value::Bool(true)),
            is_default: row["is_default"] == true,
            has_avatar: row["has_avatar"] == true,
            model: string(row, "model").to_owned(),
            provider: string(row, "provider").to_owned(),
            chat,
            chat_tip,
            preview,
            last_active,
            previous_names: row["previous_names"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            // Workers heartbeat at least once a minute while they run.
            working: worker_active > 0. && now - worker_active < 90.,
            meta_revision: row["ui_meta_revisions"][META_KEY].as_u64(),
            meta,
        })
    }

    /// Colour for the initials badge: the agent's own, else one from its name.
    pub fn swatch(&self) -> u32 {
        self.color.unwrap_or_else(|| {
            let hash = self.name.bytes().fold(0u32, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(byte.into())
            });
            COLORS[hash as usize % COLORS.len()]
        })
    }

    pub fn initial(&self) -> String {
        self.title
            .chars()
            .find(|c| !c.is_whitespace())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into())
    }

    pub fn is_chat(&self, id: &str) -> bool {
        self.chat.as_deref() == Some(id) || self.chat_tip.as_deref() == Some(id)
    }

    /// The `ui_meta` patch that writes `fields` over this agent's block.
    fn meta_patch(&self, fields: Map<String, Value>) -> Value {
        let mut block = self.meta.clone();
        block.remove("image");
        for (key, value) in fields {
            if value.is_null() {
                block.remove(&key);
            } else {
                block.insert(key, value);
            }
        }
        if !block.contains_key("created") {
            block.insert(
                "created".into(),
                json!(chrono::Utc::now().timestamp_millis()),
            );
        }
        if !block.contains_key("title") {
            block.insert("title".into(), json!(self.title));
        }
        let mut patch = json!({"name": self.name, "ui_meta": {META_KEY: block}});
        if let Some(revision) = self.meta_revision {
            patch["ui_meta_expected_revisions"] = json!({META_KEY: revision});
        }
        patch
    }
}

fn parse_color(value: &str) -> Option<u32> {
    u32::from_str_radix(value.trim().trim_start_matches('#'), 16)
        .ok()
        .filter(|_| value.trim().trim_start_matches('#').len() == 6)
}

pub(super) fn color_text(color: u32) -> String {
    format!("#{color:06x}")
}

/// The handle `message_agent` resolves: `hermes` for the default profile
/// unless a real profile already holds that name.
pub(super) fn handle(name: &str, hermes_taken: bool) -> String {
    if name.trim().eq_ignore_ascii_case("default") && !hermes_taken {
        "hermes".into()
    } else {
        name.to_owned()
    }
}

pub(super) fn hermes_taken(roster: &[Agent]) -> bool {
    roster.iter().any(|agent| agent.name == "hermes")
}

/// Mention forms of a friendly name: a slug and a squashed form, ASCII only.
pub(super) fn name_forms(value: &str) -> Vec<String> {
    let name = value.trim().to_lowercase();
    if name.is_empty() {
        return Vec::new();
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut slug = String::new();
    for c in name.chars() {
        if allowed(c) {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    let collapsed: String = name.chars().filter(|c| allowed(*c)).collect();
    let mut forms = Vec::new();
    for form in [slug, collapsed] {
        if valid_form(&form)
            && !["all", "everyone", "user", "default", "hermes"].contains(&form.as_str())
            && !forms.contains(&form)
        {
            forms.push(form);
        }
    }
    forms
}

fn valid_form(form: &str) -> bool {
    form.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && form
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The tag autocomplete inserts: a friendly-name slug, else the handle.
pub(super) fn mention_tag(agent: &Agent, hermes_taken: bool) -> String {
    [agent.title.as_str(), agent.display_name.as_str()]
        .into_iter()
        .flat_map(name_forms)
        .next()
        .unwrap_or_else(|| handle(&agent.name, hermes_taken).to_lowercase())
}

fn strip_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        out.push_str(&rest[..start]);
        match rest[start + 3..].find("```") {
            Some(end) => {
                out.push(' ');
                rest = &rest[start + 3 + end + 3..];
            }
            None => {
                rest = &rest[start..];
                break;
            }
        }
    }
    out.push_str(rest);
    let mut result = String::with_capacity(out.len());
    let mut chars = out.split('\n').peekable();
    while let Some(line) = chars.next() {
        let mut inside = false;
        let mut piece = String::new();
        for (index, part) in line.split('`').enumerate() {
            if index > 0 {
                inside = !inside;
            }
            if inside {
                piece.push(' ');
            } else {
                piece.push_str(part);
            }
        }
        // An unclosed backtick keeps the rest of the line as prose.
        if inside && line.matches('`').count() % 2 == 1 {
            piece = line.to_owned();
        }
        result.push_str(&piece);
        if chars.peek().is_some() {
            result.push('\n');
        }
    }
    result
}

/// The `@tokens` in prose, lowercased, in order.
fn mention_tokens(text: &str) -> Vec<String> {
    let prose = strip_code(text);
    let mut tokens = Vec::new();
    let bytes: Vec<char> = prose.chars().collect();
    for (index, c) in bytes.iter().enumerate() {
        if *c != '@' || (index > 0 && !bytes[index - 1].is_whitespace()) {
            continue;
        }
        let token: String = bytes[index + 1..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_' || **c == '-')
            .collect();
        if token
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            tokens.push(token.to_lowercase());
        }
    }
    tokens
}

/// The agents a message tags, skipping the one it is addressed to.
pub(super) fn resolve_mentions<'a>(
    text: &str,
    roster: &'a [Agent],
    active: Option<&str>,
) -> Vec<&'a Agent> {
    let taken = hermes_taken(roster);
    let mut by_form: HashMap<String, Option<usize>> = HashMap::new();
    for (index, agent) in roster.iter().enumerate() {
        if Some(agent.name.as_str()) == active {
            continue;
        }
        let mut forms = vec![
            handle(&agent.name, taken).to_lowercase(),
            agent.name.to_lowercase(),
        ];
        forms.extend(name_forms(&agent.title));
        forms.extend(name_forms(&agent.display_name));
        forms.sort();
        forms.dedup();
        for form in forms.into_iter().filter(|form| valid_form(form)) {
            match by_form.get(&form) {
                Some(Some(existing)) if *existing != index => {
                    by_form.insert(form, None);
                }
                Some(_) => {}
                None => {
                    by_form.insert(form, Some(index));
                }
            }
        }
    }
    // Earlier names fill gaps only; a live name always wins.
    for (index, agent) in roster.iter().enumerate() {
        if Some(agent.name.as_str()) == active {
            continue;
        }
        for name in &agent.previous_names {
            for form in name_forms(name) {
                by_form.entry(form).or_insert(Some(index));
            }
        }
    }
    let mut seen = HashSet::new();
    mention_tokens(text)
        .into_iter()
        .filter_map(|token| by_form.get(&token).copied().flatten())
        .filter(|index| seen.insert(*index))
        .map(|index| &roster[index])
        .collect()
}

/// Text appended to a message that tags agents, so the agent receiving it
/// knows who each tag means and reaches them with its own `message_agent`.
pub(super) fn mention_note(mentioned: &[&Agent], hermes_taken: bool) -> Option<String> {
    if mentioned.is_empty() {
        return None;
    }
    let lines: Vec<_> = mentioned
        .iter()
        .map(|agent| {
            let handle = handle(&agent.name, hermes_taken);
            let title = if agent.enlisted || !agent.display_name.is_empty() {
                format!(" (\"{}\")", agent.title)
            } else {
                String::new()
            };
            format!("@{handle} = agent profile \"{}\"{title}", agent.name)
        })
        .collect();
    Some(format!(
        "\n\n[@mentions resolved from the Bot Mode roster — the user is referring to: {}. If they want one of these agents contacted, compose your own message and send it with your message_agent tool (agents on other connected machines are reachable too — the Desktop relays it); never forward the user\u{2019}s text verbatim. If this session has no message_agent tool, agent messaging is unavailable here — say so.]",
        lines.join("; ")
    ))
}

/// Profile names the gateway accepts for a new profile.
pub(super) fn valid_profile_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && name != "default"
}

// ── Group chats ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Member {
    pub member_id: String,
    pub profile: String,
    pub handle: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Room {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
    pub revision: u64,
    pub latest_seq: u64,
    pub updated_at: f64,
}

impl Room {
    pub fn from_wire(row: &Value) -> Option<Self> {
        let id = string(row, "room_id");
        if id.is_empty() {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            name: string(row, "name").to_owned(),
            members: row["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|member| Member {
                    member_id: string(member, "member_id").to_owned(),
                    profile: string(member, "profile").to_owned(),
                    handle: string(member, "handle").to_owned(),
                    display_name: string(member, "display_name").to_owned(),
                })
                .collect(),
            revision: row["revision"].as_u64().unwrap_or_default(),
            latest_seq: row["latest_seq"].as_u64().unwrap_or_default(),
            updated_at: row["updated_at"].as_f64().unwrap_or_default(),
        })
    }

    pub fn member_label(&self, id: &str) -> Option<String> {
        self.members
            .iter()
            .find(|member| member.member_id == id || member.profile == id)
            .map(|member| {
                if member.display_name.is_empty() {
                    format!("@{}", member.handle)
                } else {
                    member.display_name.clone()
                }
            })
    }
}

/// What a room log line shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Line {
    User(String),
    Member {
        member: String,
        text: String,
    },
    /// A quiet status line: a turn starting, failing, the room renamed…
    Status(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RoomEvent {
    pub seq: u64,
    pub kind: String,
    pub line: Option<Line>,
    pub member: String,
}

impl RoomEvent {
    pub fn from_wire(event: &Value, room: Option<&Room>) -> Option<Self> {
        let seq = event["seq"].as_u64()?;
        let kind = string(event, "kind").to_owned();
        let payload = &event["payload"];
        let actor = &event["actor"];
        let member = Some(string(payload, "member_id"))
            .filter(|id| !id.is_empty())
            .or_else(|| Some(string(actor, "id")).filter(|id| !id.is_empty()))
            .unwrap_or_default()
            .to_owned();
        let who = || {
            room.and_then(|room| room.member_label(&member))
                .or_else(|| {
                    Some(string(actor, "display_name").to_owned()).filter(|n| !n.is_empty())
                })
                .unwrap_or_else(|| member.clone())
        };
        let line = match kind.as_str() {
            "message.user" => Some(Line::User(string(payload, "text").to_owned())),
            "message.member" => Some(Line::Member {
                member: who(),
                text: string(payload, "text").to_owned(),
            }),
            "turn.started" => Some(Line::Status(crate::i18n::format_text!(
                "{} 正在回复…",
                "{} is replying…",
                who()
            ))),
            "turn.failed" => Some(Line::Status(crate::i18n::format_text!(
                "{} 回复失败：{}",
                "{} failed: {}",
                who(),
                failure_text(&payload["error"])
            ))),
            "turn.cancelled" => Some(Line::Status(crate::i18n::format_text!(
                "{} 的回复已停止",
                "{}'s reply was stopped",
                who()
            ))),
            "member.unavailable" => Some(Line::Status(crate::i18n::format_text!(
                "{} 暂时不可用",
                "{} is unavailable",
                who()
            ))),
            "room.created" => Some(Line::Status(tr("群聊已创建").to_owned())),
            "room.renamed" => Some(Line::Status(crate::i18n::format_text!(
                "群聊改名为「{}」",
                "Group renamed to \"{}\"",
                string(payload, "name")
            ))),
            "room.members_changed" => Some(Line::Status(tr("成员已更新").to_owned())),
            "room.stop_requested" => Some(Line::Status(tr("已请求停止").to_owned())),
            _ => None,
        };
        Some(Self {
            seq,
            kind,
            line,
            member,
        })
    }
}

fn failure_text(error: &Value) -> String {
    match error {
        Value::String(text) => text.clone(),
        Value::Object(map) => map
            .get("message")
            .or_else(|| map.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_owned(),
        _ => "?".into(),
    }
}

/// Members whose turn has started and not yet ended, in the order they started.
pub(super) fn replying(events: &[RoomEvent]) -> Vec<String> {
    let mut live: Vec<String> = Vec::new();
    for event in events {
        match event.kind.as_str() {
            "turn.started" => {
                if !live.contains(&event.member) {
                    live.push(event.member.clone());
                }
            }
            "turn.settled" | "turn.failed" | "turn.cancelled" | "turn.deferred"
            | "turn.reassigned" | "member.unavailable" => {
                live.retain(|member| member != &event.member);
            }
            _ => {}
        }
    }
    live
}

/// A roster for `groups.create`: unique handles, none of them reserved.
pub(super) fn room_members(picked: &[&Agent], hermes_taken: bool) -> Vec<Value> {
    let mut used: HashSet<String> = ["all".into(), "everyone".into()].into_iter().collect();
    picked
        .iter()
        .map(|agent| {
            let base = handle(&agent.name, hermes_taken).to_lowercase();
            let mut tag = base.clone();
            let mut n = 2;
            while !used.insert(tag.clone()) {
                tag = format!("{base}{n}");
                n += 1;
            }
            let mut member = json!({"member_id": agent.name, "profile": agent.name, "handle": tag});
            if agent.title != agent.name {
                member["display_name"] = json!(agent.title);
            }
            member
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Feed {
    pub events: Vec<RoomEvent>,
    pub cursor: u64,
    pub loading: bool,
    pub again: bool,
    pub error: Option<SharedString>,
    pub sending: usize,
    pub scroll: gpui::ScrollHandle,
}

// ── State ───────────────────────────────────────────────────────────────

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Selection {
    None,
    Agent(String),
    NewAgent,
    Room(String),
    NewRoom,
}

pub(super) struct AgentForm {
    pub name: gpui::Entity<gpui_component::input::InputState>,
    pub title: gpui::Entity<gpui_component::input::InputState>,
    pub description: gpui::Entity<gpui_component::input::TextareaState>,
    pub color: Option<u32>,
    pub clone_default: bool,
    /// Editing this agent; `None` creates one.
    pub editing: Option<String>,
}

pub(super) struct RoomForm {
    pub name: gpui::Entity<gpui_component::input::InputState>,
    pub picked: Vec<String>,
}

pub(super) struct Panel {
    pub open: bool,
    pub selection: Selection,
    pub agent_form: Option<AgentForm>,
    pub room_form: Option<RoomForm>,
    pub composer: Option<gpui::Entity<gpui_component::input::InputState>>,
    composer_events: Option<gpui::Subscription>,
    pub rename: Option<gpui::Entity<gpui_component::input::InputState>>,
    pub busy: bool,
    pub error: Option<SharedString>,
    pub confirm_disband: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            selection: Selection::None,
            agent_form: None,
            room_form: None,
            composer: None,
            composer_events: None,
            rename: None,
            busy: false,
            error: None,
            confirm_disband: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Agents {
    pub roster: Vec<Agent>,
    pub ready: bool,
    pub failed: bool,
    pub loading: bool,
    pub avatars: HashMap<String, Arc<RenderImage>>,
    avatar_requests: HashSet<String>,
    /// Stored ids of every Bot Chat this window has seen.
    pub bot_chats: HashMap<String, String>,
    opening: HashSet<String>,
    pub panel: Panel,
    pub groups_capable: Option<bool>,
    /// The gateway can run members' turns (rooms can be read without it).
    pub groups_driver: bool,
    pub seatable: Vec<String>,
    pub rooms: Vec<Room>,
    pub feeds: HashMap<String, Feed>,
    pub routines: HashMap<String, Vec<Routine>>,
    poll: Option<Task<()>>,
}

#[derive(Clone)]
pub(super) struct Routine {
    pub title: String,
    pub schedule: String,
    pub enabled: bool,
}

impl Agents {
    pub fn agent(&self, name: &str) -> Option<&Agent> {
        self.roster.iter().find(|agent| agent.name == name)
    }

    pub fn room(&self, id: &str) -> Option<&Room> {
        self.rooms.iter().find(|room| room.id == id)
    }

    /// Agents the sidebar lists: enlisted ones that are not hidden, most
    /// recent first.
    pub fn listed(&self) -> Vec<&Agent> {
        let mut agents: Vec<_> = self
            .roster
            .iter()
            .filter(|agent| agent.enlisted && !agent.hidden)
            .collect();
        agents.sort_by(|a, b| {
            b.last_active
                .partial_cmp(&a.last_active)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.title.cmp(&b.title))
        });
        agents
    }

    pub fn chat_owner(&self, session: &str) -> Option<&str> {
        self.bot_chats.get(session).map(String::as_str).or_else(|| {
            self.roster
                .iter()
                .find(|agent| agent.is_chat(session))
                .map(|agent| agent.name.as_str())
        })
    }
}

pub(super) enum AgentCall {
    Roster,
    Avatar(String),
    SetAvatar(String),
    Configure(String),
    Create { name: String, meta: Value },
    ChatCreate(String),
    ChatTitle { profile: String, stored: String },
    Capabilities,
    Rooms,
    RoomCreate(String),
    Log(String),
    Send(String),
    RoomAction(String),
}

impl Desktop {
    pub(super) fn agents_connected(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.agents.ready = false;
        self.agents.groups_capable = None;
        self.agents.avatar_requests.clear();
        self.load_agents(cx);
        self.call(
            "groups.capabilities",
            json!({}),
            Call::Agents(AgentCall::Capabilities),
        );
        self.agents.poll = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if view
                    .update(cx, |this, cx| {
                        if this.out.is_some() && this.agents_visible() {
                            this.load_agents(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn agents_visible(&self) -> bool {
        self.agents.panel.open || self.sidebar_open && self.agents_expanded()
    }

    pub(super) fn agents_expanded(&self) -> bool {
        self.workspace()
            .is_none_or(|workspace| !workspace.agents_collapsed)
    }

    pub(super) fn toggle_agents_sidebar(&mut self, cx: &mut Context<Self>) {
        let expanded = self.agents_expanded();
        self.workspace_mut().agents_collapsed = expanded;
        self.persist(cx);
        if !expanded {
            self.load_agents(cx);
        }
        cx.notify();
    }

    pub(super) fn load_agents(&mut self, _cx: &mut Context<Self>) {
        if self.agents.loading || self.out.is_none() {
            return;
        }
        self.agents.loading = self.call(
            "profiles.list",
            json!({"include_sessions": true}),
            Call::Agents(AgentCall::Roster),
        );
        if self.agents.groups_capable == Some(true) {
            self.call(
                "groups.list",
                json!({"limit": 100}),
                Call::Agents(AgentCall::Rooms),
            );
        }
    }

    pub(super) fn agents_lost(&mut self, call: AgentCall, cx: &mut Context<Self>) {
        self.agents_response(
            call,
            &Value::Null,
            Some(&json!({"message": tr("未收到网关确认")})),
            None,
            cx,
        );
    }

    pub(super) fn agents_response(
        &mut self,
        call: AgentCall,
        response: &Value,
        error: Option<&Value>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match call {
            AgentCall::Roster => {
                self.agents.loading = false;
                if error.is_some() {
                    self.agents.failed = true;
                } else if let Some(rows) = response["profiles"].as_array() {
                    let now = chrono::Utc::now().timestamp_millis() as f64 / 1000.;
                    self.agents.roster = rows
                        .iter()
                        .filter_map(|row| Agent::from_wire(row, now))
                        .collect();
                    self.agents.ready = true;
                    self.agents.failed = false;
                    for agent in &self.agents.roster {
                        for id in [&agent.chat, &agent.chat_tip].into_iter().flatten() {
                            self.agents.bot_chats.insert(id.clone(), agent.name.clone());
                        }
                    }
                    let wanted: Vec<_> = self
                        .agents
                        .roster
                        .iter()
                        .filter(|agent| {
                            agent.has_avatar && !self.agents.avatar_requests.contains(&agent.name)
                        })
                        .map(|agent| agent.name.clone())
                        .collect();
                    for name in wanted {
                        self.agents.avatar_requests.insert(name.clone());
                        self.call(
                            "profiles.get_asset",
                            json!({"name": name, "asset": "avatar"}),
                            Call::Agents(AgentCall::Avatar(name)),
                        );
                    }
                    self.refresh_agent_routines(cx);
                }
                cx.notify();
            }
            AgentCall::Avatar(name) => {
                if error.is_some() || response["found"] != true {
                    self.agents.avatars.remove(&name);
                    cx.notify();
                    return;
                }
                let data = string(response, "data").to_owned();
                let job = self.runtime.spawn_blocking(move || {
                    let raw = data.split_once(',').map_or(data.as_str(), |(_, body)| body);
                    let bytes = base64::engine::general_purpose::STANDARD.decode(raw.trim())?;
                    crate::media::render_encoded_image(&bytes, AVATAR_SIZE, AVATAR_SIZE)
                });
                cx.spawn(async move |view, cx| {
                    if let Ok(Ok(image)) = job.await {
                        let _ = view.update(cx, |this, cx| {
                            this.agents.avatars.insert(name, image);
                            cx.notify();
                        });
                    }
                })
                .detach();
            }
            AgentCall::SetAvatar(name) | AgentCall::Configure(name) => {
                self.agents.panel.busy = false;
                if let Some(error) = error {
                    self.agents.panel.error = Some(rpc_error(error).into());
                } else {
                    self.agents.avatar_requests.remove(&name);
                    self.agents.panel.error = None;
                }
                self.load_agents(cx);
                cx.notify();
            }
            AgentCall::Create { name, meta } => {
                if let Some(error) = error {
                    self.agents.panel.busy = false;
                    self.agents.panel.error = Some(rpc_error(error).into());
                    cx.notify();
                    return;
                }
                self.call(
                    "profiles.configure",
                    json!({"name": name, "ui_meta": {META_KEY: meta}}),
                    Call::Agents(AgentCall::Configure(name.clone())),
                );
                self.agents.panel.agent_form = None;
                self.agents.panel.selection = Selection::Agent(name);
                cx.notify();
            }
            AgentCall::ChatCreate(profile) => {
                let runtime = string(response, "session_id").to_owned();
                let stored = string(response, "stored_session_id").to_owned();
                if let Some(error) = error
                    .or_else(|| (runtime.is_empty() || stored.is_empty()).then_some(&Value::Null))
                {
                    self.agents.opening.remove(&profile);
                    self.banner = Some(if error.is_null() {
                        tr("网关没有返回新会话").into()
                    } else {
                        rpc_error(error).into()
                    });
                    cx.notify();
                    return;
                }
                // The session authority resolves-or-creates a titled chat in
                // one step; the older route titles it lazily, so claim the
                // registry name at once before anything else can.
                if self.canonical {
                    self.agents.opening.remove(&profile);
                    self.agents
                        .bot_chats
                        .insert(stored.clone(), profile.clone());
                    if let Some(window) = window {
                        self.open_agent_tab(&profile, &stored, window, cx);
                    }
                    self.load_agents(cx);
                    return;
                }
                self.call(
                    "session.title",
                    json!({"session_id": runtime, "title": BOT_CHAT_TITLE}),
                    Call::Agents(AgentCall::ChatTitle { profile, stored }),
                );
            }
            AgentCall::ChatTitle { profile, stored } => {
                self.agents.opening.remove(&profile);
                if let Some(error) = error {
                    // Another writer may have claimed the name first: adopt it.
                    if rpc_error(error).to_lowercase().contains("already in use") {
                        self.load_agents(cx);
                    } else {
                        self.banner = Some(rpc_error(error).into());
                    }
                    cx.notify();
                    return;
                }
                self.agents
                    .bot_chats
                    .insert(stored.clone(), profile.clone());
                if let Some(window) = window {
                    self.open_agent_tab(&profile, &stored, window, cx);
                }
                self.load_agents(cx);
            }
            AgentCall::Capabilities => {
                let methods: HashSet<&str> = response["methods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let capable = error.is_none()
                    && ["groups.list", "groups.create", "groups.send", "groups.log"]
                        .iter()
                        .all(|method| methods.is_empty() || methods.contains(method));
                self.agents.groups_capable = Some(capable);
                self.agents.groups_driver = response["driver"] != false;
                self.agents.seatable = response["seatable_profiles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|row| row.as_str().or_else(|| row["name"].as_str()))
                    .map(str::to_owned)
                    .collect();
                if capable {
                    self.call(
                        "groups.list",
                        json!({"limit": 100}),
                        Call::Agents(AgentCall::Rooms),
                    );
                }
                cx.notify();
            }
            AgentCall::Rooms => {
                if error.is_none() {
                    let mut rooms: Vec<_> = response["rooms"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Room::from_wire)
                        .collect();
                    rooms.sort_by(|a, b| {
                        b.updated_at
                            .partial_cmp(&a.updated_at)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    self.agents.rooms = rooms;
                    self.agents
                        .feeds
                        .retain(|id, _| self.agents.rooms.iter().any(|room| &room.id == id));
                }
                cx.notify();
            }
            AgentCall::RoomCreate(id) => {
                self.agents.panel.busy = false;
                if let Some(error) = error {
                    self.agents.panel.error = Some(rpc_error(error).into());
                } else {
                    if let Some(room) = Room::from_wire(&response["room"]) {
                        self.agents.rooms.retain(|existing| existing.id != room.id);
                        self.agents.rooms.insert(0, room);
                    }
                    self.agents.panel.room_form = None;
                    self.agents.panel.error = None;
                    if let Some(window) = window {
                        self.select_room(&id, window, cx);
                    }
                }
                cx.notify();
            }
            AgentCall::Log(id) => {
                let room = self.agents.room(&id).cloned();
                let feed = self.agents.feeds.entry(id.clone()).or_default();
                feed.loading = false;
                if let Some(error) = error {
                    feed.error = Some(rpc_error(error).into());
                    cx.notify();
                    return;
                }
                feed.error = None;
                let events: Vec<_> = response["events"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|event| RoomEvent::from_wire(event, room.as_ref()))
                    .collect();
                let full = events.len() as u64 >= LOG_PAGE;
                let before = feed.events.len();
                for event in events {
                    // Apply only what follows the cursor, so the view stays a
                    // prefix of the log however pages overlap.
                    if event.seq > feed.cursor {
                        feed.cursor = event.seq;
                        feed.events.push(event);
                    }
                }
                if feed.events.len() > before {
                    feed.scroll.scroll_to_bottom();
                }
                let again = std::mem::take(&mut feed.again) || full;
                if again {
                    self.fetch_room_log(&id);
                }
                cx.notify();
            }
            AgentCall::Send(id) => {
                if let Some(feed) = self.agents.feeds.get_mut(&id) {
                    feed.sending = feed.sending.saturating_sub(1);
                    if let Some(error) = error {
                        feed.error = Some(rpc_error(error).into());
                    }
                }
                self.fetch_room_log(&id);
                cx.notify();
            }
            AgentCall::RoomAction(id) => {
                self.agents.panel.busy = false;
                self.agents.panel.confirm_disband = false;
                if let Some(error) = error {
                    self.agents.panel.error = Some(rpc_error(error).into());
                } else {
                    self.agents.panel.error = None;
                    if response.get("tombstone").is_some() {
                        self.agents.rooms.retain(|room| room.id != id);
                        self.agents.feeds.remove(&id);
                        if self.agents.panel.selection == Selection::Room(id.clone()) {
                            self.agents.panel.selection = Selection::None;
                        }
                    } else if let Some(room) = Room::from_wire(&response["room"]) {
                        if let Some(existing) =
                            self.agents.rooms.iter_mut().find(|r| r.id == room.id)
                        {
                            *existing = room;
                        }
                    }
                    self.fetch_room_log(&id);
                }
                self.call(
                    "groups.list",
                    json!({"limit": 100}),
                    Call::Agents(AgentCall::Rooms),
                );
                cx.notify();
            }
        }
    }

    /// `groups.changed` names the rooms that moved; none means all of them.
    pub(super) fn groups_changed(&mut self, payload: &Value) {
        let named: Option<Vec<String>> = payload["room_ids"].as_array().map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        let open: Vec<String> = self.agents.feeds.keys().cloned().collect();
        for id in open {
            if named.as_ref().is_none_or(|named| named.contains(&id)) {
                self.fetch_room_log(&id);
            }
        }
        if self.agents_visible() && self.agents.groups_capable == Some(true) {
            self.call(
                "groups.list",
                json!({"limit": 100}),
                Call::Agents(AgentCall::Rooms),
            );
        }
    }

    pub(super) fn fetch_room_log(&mut self, id: &str) {
        let feed = self.agents.feeds.entry(id.to_owned()).or_default();
        if feed.loading {
            feed.again = true;
            return;
        }
        let since = feed.cursor;
        let sent = self.call(
            "groups.log",
            json!({"room_id": id, "since_seq": since, "limit": LOG_PAGE}),
            Call::Agents(AgentCall::Log(id.to_owned())),
        );
        if let Some(feed) = self.agents.feeds.get_mut(id) {
            feed.loading = sent;
        }
    }

    // ── Bot Chat ────────────────────────────────────────────────────────

    /// The agent whose Bot Chat the current tab shows.
    pub(super) fn current_bot_chat(&self) -> Option<String> {
        let id = self.selected.as_ref()?;
        self.agents.chat_owner(id).map(str::to_owned)
    }

    pub(super) fn open_bot_chat(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(agent) = self.agents.agent(name).cloned() else {
            return;
        };
        if !agent.enlisted {
            // Enlisting turns on agent-to-agent messaging on this gateway.
            let patch = agent.meta_patch(Map::new());
            self.call(
                "profiles.configure",
                patch,
                Call::Agents(AgentCall::Configure(agent.name.clone())),
            );
        }
        if let Some(id) = agent.chat.clone() {
            self.open_agent_tab(name, &id, window, cx);
            return;
        }
        if !self.agents.opening.insert(name.to_owned()) {
            return;
        }
        let mut params =
            hermes_client_core::create(self.canonical, &uuid::Uuid::new_v4().to_string());
        params["profile"] = json!(name);
        params["title"] = json!(BOT_CHAT_TITLE);
        params["hidden"] = json!(true);
        params["follow_profile_config"] = json!(true);
        let sent = self.call(
            "session.create",
            params,
            Call::Agents(AgentCall::ChatCreate(name.to_owned())),
        );
        if !sent {
            self.agents.opening.remove(name);
        }
        cx.notify();
    }

    fn open_agent_tab(
        &mut self,
        name: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = self
            .agents
            .agent(name)
            .map_or_else(|| name.to_owned(), |agent| agent.title.clone());
        self.agents.bot_chats.insert(id.to_owned(), name.to_owned());
        let summary = Summary {
            id: id.to_owned(),
            title: title.into(),
            pinned: false,
            archived: false,
            unread: false,
            profile: name.to_owned(),
            updated_at: chrono::Utc::now().timestamp(),
            lineage_root: String::new(),
            branch_parent: String::new(),
        };
        self.close_agents(window, cx);
        self.open_session(&summary, true, window, cx);
    }

    pub(super) fn agent_opening(&self, name: &str) -> bool {
        self.agents.opening.contains(name)
    }

    /// `/new` in a Bot Chat compacts it instead: the conversation never resets.
    pub(super) fn compact_bot_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.current_bot_chat().is_none() {
            return false;
        }
        self.banner = Some(tr("Bot Chat 不会重开新会话，已改为压缩上下文").into());
        self.send_text("/compress".to_owned(), Vec::new(), None, None, window, cx);
        cx.notify();
        true
    }

    /// The text a message goes out with: the user's words plus, when they tag
    /// agents, the identification note.
    pub(super) fn agent_wire_text(&self, key: &str, text: &str) -> Option<String> {
        if !self.agents.roster.iter().any(|agent| agent.enlisted) {
            return None;
        }
        let profile = self
            .sessions
            .get(key)
            .map(|session| session.profile.as_str())
            .filter(|profile| !profile.is_empty())
            .unwrap_or(&self.profiles.serving);
        let mentioned = resolve_mentions(text, &self.agents.roster, Some(profile));
        let note = mention_note(&mentioned, hermes_taken(&self.agents.roster))?;
        Some(format!("{text}{note}"))
    }

    /// Agents offered by `@` completion, matching what was typed.
    pub(super) fn agent_completions(&self, word: &str) -> Vec<(String, String)> {
        let Some(typed) = word.strip_prefix('@') else {
            return Vec::new();
        };
        if typed.contains(':') || !self.agents.roster.iter().any(|agent| agent.enlisted) {
            return Vec::new();
        }
        let typed = typed.to_lowercase();
        let taken = hermes_taken(&self.agents.roster);
        let active = self.current_bot_chat();
        self.agents
            .roster
            .iter()
            .filter(|agent| Some(&agent.name) != active.as_ref())
            .filter_map(|agent| {
                let tag = mention_tag(agent, taken);
                let hit = tag.starts_with(&typed)
                    || agent.name.to_lowercase().starts_with(&typed)
                    || agent.title.to_lowercase().contains(&typed);
                hit.then(|| (format!("@{tag}"), agent.title.clone()))
            })
            .take(8)
            .collect()
    }

    // ── Routines ────────────────────────────────────────────────────────

    fn refresh_agent_routines(&mut self, cx: &mut Context<Self>) {
        let Selection::Agent(name) = self.agents.panel.selection.clone() else {
            return;
        };
        if !self.agents.panel.open {
            return;
        }
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        let job = self.runtime.spawn({
            let name = name.clone();
            async move {
                gateway
                    .api(
                        reqwest::Method::GET,
                        "api/cron/jobs",
                        &[("profile", name)],
                        None,
                    )
                    .await
            }
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(reply)) = job.await else { return };
            let rows = reply
                .as_array()
                .or_else(|| reply["jobs"].as_array())
                .cloned()
                .unwrap_or_default();
            let routines = rows
                .iter()
                .map(|job| Routine {
                    title: routine_title(string(job, "name")),
                    schedule: job["schedule_display"]
                        .as_str()
                        .or_else(|| job["schedule"].as_str())
                        .or_else(|| job["schedule"]["display"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    enabled: job["enabled"] != false && job["state"] != "paused",
                })
                .collect();
            let _ = view.update(cx, |this, cx| {
                this.agents.routines.insert(name, routines);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_agent_routines(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The cron manager follows the active tab's profile, so open the
        // agent's chat first.
        self.open_bot_chat(name, window, cx);
        self.open_cron(None, window, cx);
    }

    // ── Panel ───────────────────────────────────────────────────────────

    pub(super) fn open_agents(
        &mut self,
        selection: Selection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.out.is_none() {
            return;
        }
        self.close_cron(window, cx);
        self.close_files(window, cx);
        self.close_review(window, cx);
        self.close_palette(window, cx);
        self.close_profile_editor(window, cx);
        self.agents.panel.open = true;
        self.agents.panel.error = None;
        self.load_agents(cx);
        match selection {
            Selection::NewAgent => self.start_agent_form(None, window, cx),
            Selection::NewRoom => self.start_room_form(window, cx),
            Selection::Room(id) => self.select_room(&id, window, cx),
            other => {
                self.agents.panel.selection = other;
                self.refresh_agent_routines(cx);
            }
        }
        self.workspace_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agents.panel.open {
            return;
        }
        self.agents.panel.open = false;
        self.agents.panel.agent_form = None;
        self.agents.panel.room_form = None;
        self.agents.panel.rename = None;
        self.agents.panel.confirm_disband = false;
        self.workspace_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn select_agent(&mut self, name: &str, cx: &mut Context<Self>) {
        self.agents.panel.selection = Selection::Agent(name.to_owned());
        self.agents.panel.agent_form = None;
        self.agents.panel.room_form = None;
        self.agents.panel.error = None;
        self.agents.panel.confirm_disband = false;
        self.refresh_agent_routines(cx);
        cx.notify();
    }

    pub(super) fn select_room(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.agents.panel.selection = Selection::Room(id.to_owned());
        self.agents.panel.agent_form = None;
        self.agents.panel.room_form = None;
        self.agents.panel.error = None;
        self.agents.panel.confirm_disband = false;
        self.agents.panel.rename = None;
        let composer = cx.new(|cx| {
            gpui_component::input::InputState::new(window, cx)
                .placeholder(tr("发消息，用 @ 点名某个成员，@all 叫所有人"))
        });
        self.agents.panel.composer_events = Some(cx.subscribe_in(
            &composer,
            window,
            |this, _, event, window, cx| {
                if let gpui_component::input::InputEvent::PressEnter { shift: false, .. } = event {
                    this.send_room_message(window, cx);
                }
            },
        ));
        composer.update(cx, |field, cx| field.focus(window, cx));
        self.agents.panel.composer = Some(composer);
        self.fetch_room_log(id);
        cx.notify();
    }

    pub(super) fn start_agent_form(
        &mut self,
        editing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = editing
            .as_deref()
            .and_then(|name| self.agents.agent(name))
            .cloned();
        let name = cx.new(|cx| {
            let mut state = gpui_component::input::InputState::new(window, cx)
                .placeholder(tr("英文小写，例如 research"));
            if let Some(agent) = &agent {
                state.set_value(agent.name.clone(), window, cx);
            }
            state
        });
        let title = cx.new(|cx| {
            let mut state = gpui_component::input::InputState::new(window, cx)
                .placeholder(tr("显示名，例如 研究助理"));
            if let Some(agent) = &agent {
                state.set_value(agent.title.clone(), window, cx);
            }
            state
        });
        let description = cx.new(|cx| {
            let mut state = gpui_component::input::TextareaState::new(window, cx)
                .placeholder(tr("它负责什么（可选）"));
            if let Some(agent) = &agent {
                state.set_value(agent.description.clone(), window, cx);
            }
            state
        });
        self.agents.panel.agent_form = Some(AgentForm {
            name,
            title,
            description,
            color: agent.as_ref().and_then(|agent| agent.color),
            clone_default: true,
            editing: agent.map(|agent| agent.name),
        });
        if self
            .agents
            .panel
            .agent_form
            .as_ref()
            .is_some_and(|form| form.editing.is_none())
        {
            self.agents.panel.selection = Selection::NewAgent;
        }
        self.agents.panel.room_form = None;
        self.agents.panel.error = None;
        cx.notify();
    }

    pub(super) fn submit_agent_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.agents.panel.agent_form.as_ref() else {
            return;
        };
        if self.agents.panel.busy {
            return;
        }
        let name = form.name.read(cx).value().trim().to_owned();
        let title = form.title.read(cx).value().trim().to_owned();
        let description = form.description.read(cx).value().trim().to_owned();
        let mut fields = Map::new();
        fields.insert(
            "title".into(),
            json!(if title.is_empty() {
                name.clone()
            } else {
                title
            }),
        );
        fields.insert(
            "description".into(),
            if description.is_empty() {
                Value::Null
            } else {
                json!(description)
            },
        );
        fields.insert(
            "color".into(),
            form.color
                .map_or(Value::Null, |color| json!(color_text(color))),
        );
        if let Some(editing) = form.editing.clone() {
            let Some(agent) = self.agents.agent(&editing) else {
                return;
            };
            let patch = agent.meta_patch(fields);
            self.agents.panel.busy = self.call(
                "profiles.configure",
                patch,
                Call::Agents(AgentCall::Configure(editing)),
            );
            self.agents.panel.agent_form = None;
            cx.notify();
            return;
        }
        if !valid_profile_name(&name) {
            self.agents.panel.error =
                Some(tr("名字只能用英文小写字母、数字、- 和 _，并以字母或数字开头").into());
            cx.notify();
            return;
        }
        if self.agents.agent(&name).is_some() {
            self.agents.panel.error = Some(tr("已经有同名的档案了").into());
            cx.notify();
            return;
        }
        fields.retain(|_, value| !value.is_null());
        fields.insert(
            "created".into(),
            json!(chrono::Utc::now().timestamp_millis()),
        );
        let meta = Value::Object(fields);
        let mut params = json!({"name": name});
        if let Some(description) = meta["description"].as_str() {
            params["description"] = json!(description);
        }
        if form.clone_default {
            if let Some(default) = self.agents.roster.iter().find(|agent| agent.is_default) {
                params["clone_from"] = json!(default.name);
            }
        }
        self.agents.panel.error = None;
        self.agents.panel.busy = self.call(
            "profiles.create",
            params,
            Call::Agents(AgentCall::Create { name, meta }),
        );
        cx.notify();
    }

    pub(super) fn set_agent_hidden(&mut self, name: &str, hidden: bool, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.agent(name) else {
            return;
        };
        let mut fields = Map::new();
        fields.insert(
            "hidden".into(),
            if hidden { json!(true) } else { Value::Null },
        );
        let patch = agent.meta_patch(fields);
        self.agents.panel.busy = self.call(
            "profiles.configure",
            patch,
            Call::Agents(AgentCall::Configure(name.to_owned())),
        );
        cx.notify();
    }

    pub(super) fn enlist_agent(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.agent(name) else {
            return;
        };
        let patch = agent.meta_patch(Map::new());
        self.agents.panel.busy = self.call(
            "profiles.configure",
            patch,
            Call::Agents(AgentCall::Configure(name.to_owned())),
        );
        cx.notify();
    }

    pub(super) fn choose_agent_avatar(&mut self, name: &str, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let name = name.to_owned();
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read(&path);
            let _ = view.update(cx, |this, cx| match read {
                Ok(bytes) if bytes.len() <= 2 * 1024 * 1024 => {
                    let Ok(format) = image::guess_format(&bytes) else {
                        this.agents.panel.error = Some(tr("请选择 PNG、JPEG 或 WebP 图片").into());
                        cx.notify();
                        return;
                    };
                    let mime = match format {
                        image::ImageFormat::Png => "image/png",
                        image::ImageFormat::Jpeg => "image/jpeg",
                        image::ImageFormat::WebP => "image/webp",
                        _ => {
                            this.agents.panel.error =
                                Some(tr("请选择 PNG、JPEG 或 WebP 图片").into());
                            cx.notify();
                            return;
                        }
                    };
                    let data = format!(
                        "data:{mime};base64,{}",
                        base64::engine::general_purpose::STANDARD.encode(&bytes)
                    );
                    this.agents.panel.busy = this.call(
                        "profiles.set_asset",
                        json!({"name": name, "asset": "avatar", "data": data}),
                        Call::Agents(AgentCall::SetAvatar(name.clone())),
                    );
                    cx.notify();
                }
                Ok(_) => {
                    this.agents.panel.error = Some(tr("头像不能超过 2 MB").into());
                    cx.notify();
                }
                Err(error) => {
                    this.agents.panel.error = Some(error.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn clear_agent_avatar(&mut self, name: &str, cx: &mut Context<Self>) {
        self.agents.avatars.remove(name);
        self.agents.panel.busy = self.call(
            "profiles.set_asset",
            json!({"name": name, "asset": "avatar", "clear": true}),
            Call::Agents(AgentCall::SetAvatar(name.to_owned())),
        );
        cx.notify();
    }

    // ── Group chats ─────────────────────────────────────────────────────

    pub(super) fn start_room_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            gpui_component::input::InputState::new(window, cx).placeholder(tr("群聊名字"))
        });
        self.agents.panel.room_form = Some(RoomForm {
            name,
            picked: Vec::new(),
        });
        self.agents.panel.agent_form = None;
        self.agents.panel.selection = Selection::NewRoom;
        self.agents.panel.error = None;
        // Who may take a seat changes as agents are made; ask again.
        self.call(
            "groups.capabilities",
            json!({}),
            Call::Agents(AgentCall::Capabilities),
        );
        cx.notify();
    }

    pub(super) fn seatable(&self, name: &str) -> bool {
        self.agents.seatable.iter().any(|seat| seat == name)
    }

    pub(super) fn toggle_room_member(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(form) = self.agents.panel.room_form.as_mut() else {
            return;
        };
        if let Some(index) = form.picked.iter().position(|picked| picked == name) {
            form.picked.remove(index);
        } else if form.picked.len() < MAX_MEMBERS {
            form.picked.push(name.to_owned());
        }
        cx.notify();
    }

    pub(super) fn submit_room_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.agents.panel.room_form.as_ref() else {
            return;
        };
        if self.agents.panel.busy {
            return;
        }
        let picked: Vec<_> = form
            .picked
            .iter()
            .filter_map(|name| self.agents.agent(name))
            .collect();
        if !(MIN_MEMBERS..=MAX_MEMBERS).contains(&picked.len()) {
            self.agents.panel.error = Some(tr("群聊需要 2 到 6 个成员").into());
            cx.notify();
            return;
        }
        let mut name = form.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            name = picked
                .iter()
                .map(|agent| agent.title.as_str())
                .collect::<Vec<_>>()
                .join("、");
        }
        let members = room_members(&picked, hermes_taken(&self.agents.roster));
        let id = format!("room-{}", uuid::Uuid::new_v4().simple());
        self.agents.panel.error = None;
        self.agents.panel.busy = self.call(
            "groups.create",
            json!({"room_id": id, "name": name, "members": members}),
            Call::Agents(AgentCall::RoomCreate(id.clone())),
        );
        cx.notify();
    }

    pub(super) fn send_room_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Selection::Room(id) = self.agents.panel.selection.clone() else {
            return;
        };
        let Some(composer) = self.agents.panel.composer.clone() else {
            return;
        };
        let text = composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let event = uuid::Uuid::new_v4().simple().to_string();
        let sent = self.call(
            "groups.send",
            json!({"room_id": id, "event_id": event, "payload": {"text": text, "thread_id": event}}),
            Call::Agents(AgentCall::Send(id.clone())),
        );
        if sent {
            self.agents.feeds.entry(id).or_default().sending += 1;
            composer.update(cx, |field, cx| field.set_value("", window, cx));
        }
        cx.notify();
    }

    pub(super) fn stop_room(&mut self, id: &str, cx: &mut Context<Self>) {
        self.agents.panel.busy = self.call(
            "groups.stop",
            json!({"room_id": id, "cancel_id": uuid::Uuid::new_v4().simple().to_string()}),
            Call::Agents(AgentCall::RoomAction(id.to_owned())),
        );
        cx.notify();
    }

    pub(super) fn start_room_rename(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .agents
            .room(id)
            .map(|room| room.name.clone())
            .unwrap_or_default();
        self.agents.panel.rename = Some(cx.new(|cx| {
            let mut state = gpui_component::input::InputState::new(window, cx);
            state.set_value(current, window, cx);
            state
        }));
        cx.notify();
    }

    pub(super) fn submit_room_rename(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(field) = self.agents.panel.rename.take() else {
            return;
        };
        let name = field.read(cx).value().trim().to_owned();
        if name.is_empty() || self.agents.room(id).is_some_and(|room| room.name == name) {
            cx.notify();
            return;
        }
        self.agents.panel.busy = self.call(
            "groups.rename",
            json!({"room_id": id, "event_id": uuid::Uuid::new_v4().simple().to_string(), "name": name}),
            Call::Agents(AgentCall::RoomAction(id.to_owned())),
        );
        cx.notify();
    }

    pub(super) fn disband_room(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.agents.panel.confirm_disband {
            self.agents.panel.confirm_disband = true;
            cx.notify();
            return;
        }
        self.agents.panel.busy = self.call(
            "groups.disband",
            json!({"room_id": id}),
            Call::Agents(AgentCall::RoomAction(id.to_owned())),
        );
        cx.notify();
    }
}

/// A routine's own name, without the classic `[bot:<name>]` prefix.
pub(super) fn routine_title(name: &str) -> String {
    let trimmed = name.trim();
    if let Some(rest) = trimmed.strip_prefix("[bot:") {
        if let Some((_, title)) = rest.split_once(']') {
            return title.trim().to_owned();
        }
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, title: Option<&str>) -> Agent {
        let mut row = json!({"name": name, "is_default": name == "default"});
        if let Some(title) = title {
            row["ui_meta"] = json!({"hermes-bots": {"title": title}});
        }
        Agent::from_wire(&row, 0.).unwrap()
    }

    #[test]
    fn roster_row_reads_meta_chat_and_revision() {
        let row = json!({
            "name": "ops", "is_default": false, "model": "gpt", "has_avatar": true,
            "display_name": "", "description": "core text",
            "ui_meta_revisions": {"hermes-bots": 3},
            "ui_meta": {"hermes-bots": {"title": "Ops Desk", "color": "#3e8e83", "hidden": true}},
            "canonical_session": {"id": "s1", "resolved_id": "s2", "preview": "hi", "last_active": 10.0},
            "worker_session": {"last_active": 95.0},
        });
        let agent = Agent::from_wire(&row, 100.).unwrap();
        assert_eq!(agent.title, "Ops Desk");
        assert_eq!(agent.description, "core text");
        assert_eq!(agent.color, Some(0x3e8e83));
        assert!(agent.enlisted && agent.hidden && agent.has_avatar && agent.working);
        assert!(agent.is_chat("s1") && agent.is_chat("s2") && !agent.is_chat("s3"));
        assert_eq!(agent.preview, "hi");
        let patch = agent.meta_patch(Map::new());
        assert_eq!(patch["ui_meta_expected_revisions"]["hermes-bots"], 3);
        assert_eq!(patch["ui_meta"]["hermes-bots"]["title"], "Ops Desk");
        assert!(patch["ui_meta"]["hermes-bots"]["created"].is_i64());
    }

    #[test]
    fn plain_profile_is_not_enlisted_and_default_is_hermes() {
        let default = agent("default", None);
        assert!(!default.enlisted);
        assert_eq!(default.title, "Hermes");
        assert_eq!(handle("default", false), "hermes");
        assert_eq!(handle("default", true), "default");
        let patch = default.meta_patch(Map::new());
        assert_eq!(patch["ui_meta"]["hermes-bots"]["title"], "Hermes");
        assert!(patch.get("ui_meta_expected_revisions").is_none());
    }

    #[test]
    fn meta_patch_removes_nulls_and_keeps_other_keys() {
        let row = json!({"name": "a", "ui_meta": {"hermes-bots": {"title": "A", "sectionId": "x", "image": "big"}}});
        let agent = Agent::from_wire(&row, 0.).unwrap();
        let mut fields = Map::new();
        fields.insert("title".into(), Value::Null);
        fields.insert("color".into(), json!("#112233"));
        let block = &agent.meta_patch(fields)["ui_meta"]["hermes-bots"];
        assert_eq!(block["sectionId"], "x");
        assert_eq!(block["color"], "#112233");
        assert!(block.get("image").is_none());
        // A missing title is filled from the roster so the block stays usable.
        assert_eq!(block["title"], "A");
    }

    #[test]
    fn name_forms_match_official_slugs() {
        assert_eq!(
            name_forms("Research Buddy"),
            ["research-buddy", "researchbuddy"]
        );
        assert_eq!(name_forms("ops"), ["ops"]);
        assert!(name_forms("研究助理").is_empty());
        assert!(name_forms("All").is_empty());
        assert!(name_forms("hermes").is_empty());
    }

    #[test]
    fn mentions_resolve_by_handle_title_and_previous_name() {
        let mut research = agent("research", Some("Research Buddy"));
        research.previous_names = vec!["scout".into()];
        let roster = vec![agent("default", None), research, agent("ops", Some("运维"))];
        let names = |text: &str, active: Option<&str>| -> Vec<String> {
            resolve_mentions(text, &roster, active)
                .into_iter()
                .map(|agent| agent.name.clone())
                .collect()
        };
        assert_eq!(
            names("@research-buddy and @OPS please", None),
            ["research", "ops"]
        );
        assert_eq!(names("ask @hermes", None), ["default"]);
        assert_eq!(names("ask @scout", None), ["research"]);
        assert_eq!(names("mail me at a@ops.com", None), Vec::<String>::new());
        assert_eq!(
            names("`@ops` and ```\n@research\n```", None),
            Vec::<String>::new()
        );
        assert_eq!(names("@ops @ops", None), ["ops"]);
        assert_eq!(names("@ops hi", Some("ops")), Vec::<String>::new());
        assert_eq!(names("@nobody", None), Vec::<String>::new());
    }

    #[test]
    fn ambiguous_titles_do_not_resolve() {
        let roster = vec![agent("a", Some("Helper")), agent("b", Some("Helper"))];
        assert!(resolve_mentions("@helper", &roster, None).is_empty());
        assert_eq!(resolve_mentions("@b", &roster, None)[0].name, "b");
    }

    #[test]
    fn note_matches_official_wording() {
        let roster = vec![
            agent("research", Some("Research Buddy")),
            agent("default", None),
        ];
        let mentioned = resolve_mentions("@research-buddy @hermes", &roster, None);
        let note = mention_note(&mentioned, false).unwrap();
        assert!(note.starts_with(
            "\n\n[@mentions resolved from the Bot Mode roster — the user is referring to: @research = agent profile \"research\" (\"Research Buddy\"); @hermes = agent profile \"default\"."
        ));
        assert!(note.ends_with("agent messaging is unavailable here — say so.]"));
        assert!(mention_note(&[], false).is_none());
    }

    #[test]
    fn tags_prefer_friendly_slug() {
        assert_eq!(
            mention_tag(&agent("research", Some("Research Buddy")), false),
            "research-buddy"
        );
        assert_eq!(mention_tag(&agent("ops", Some("运维")), false), "ops");
        assert_eq!(mention_tag(&agent("default", None), false), "hermes");
    }

    #[test]
    fn profile_names() {
        assert!(valid_profile_name("research_2") && valid_profile_name("ops-desk"));
        assert!(
            !valid_profile_name("Ops")
                && !valid_profile_name("-x")
                && !valid_profile_name("default")
        );
        assert!(!valid_profile_name("研究"));
    }

    #[test]
    fn room_roster_has_unique_unreserved_handles() {
        let picked = [
            agent("default", None),
            agent("ops", Some("Ops")),
            agent("all", None),
        ];
        let refs: Vec<_> = picked.iter().collect();
        let members = room_members(&refs, false);
        assert_eq!(members[0]["handle"], "hermes");
        assert_eq!(members[0]["profile"], "default");
        assert_eq!(members[0]["display_name"], "Hermes");
        assert_eq!(members[1]["handle"], "ops");
        assert_eq!(members[1]["display_name"], "Ops");
        assert_eq!(members[2]["handle"], "all2");
        assert!(members[2].get("display_name").is_none());
    }

    #[test]
    fn room_events_become_lines_and_live_turns() {
        let room = Room::from_wire(&json!({
            "room_id": "r", "name": "Team", "revision": 1, "latest_seq": 4,
            "members": [{"member_id": "ops", "profile": "ops", "handle": "ops", "display_name": "Ops"}],
        }))
        .unwrap();
        let wire = [
            json!({"seq": 1, "kind": "message.user", "actor": {"kind": "user", "id": "u"}, "payload": {"text": "@ops hi", "thread_id": "t"}}),
            json!({"seq": 2, "kind": "turn.started", "actor": {"kind": "gateway", "id": "g"}, "payload": {"member_id": "ops"}}),
            json!({"seq": 3, "kind": "message.member", "actor": {"kind": "member", "id": "ops"}, "payload": {"member_id": "ops", "text": "hello"}}),
            json!({"seq": 4, "kind": "room.activity", "actor": {"kind": "gateway", "id": "g"}, "payload": {}}),
        ];
        let events: Vec<_> = wire
            .iter()
            .filter_map(|event| RoomEvent::from_wire(event, Some(&room)))
            .collect();
        assert_eq!(events[0].line, Some(Line::User("@ops hi".into())));
        assert_eq!(
            events[2].line,
            Some(Line::Member {
                member: "Ops".into(),
                text: "hello".into()
            })
        );
        assert_eq!(events[3].line, None);
        assert_eq!(replying(&events), ["ops"]);
        let settled = RoomEvent::from_wire(
            &json!({"seq": 5, "kind": "turn.settled", "actor": {"kind": "gateway"}, "payload": {"member_id": "ops"}}),
            Some(&room),
        )
        .unwrap();
        let mut all = events.clone();
        all.push(settled);
        assert!(replying(&all).is_empty());
    }

    #[test]
    fn routine_titles_drop_classic_prefix() {
        assert_eq!(routine_title("[bot:ops] Morning digest"), "Morning digest");
        assert_eq!(routine_title("Weekly report"), "Weekly report");
    }

    #[test]
    fn transcript_hides_the_mention_note() {
        let roster = vec![agent("ops", Some("Ops"))];
        let note = mention_note(&resolve_mentions("@ops hi", &roster, None), false).unwrap();
        let wire = format!("@ops hi{note}");
        assert_eq!(crate::media::strip_mention_note(&wire), Some("@ops hi"));
        assert_eq!(crate::media::strip_mention_note("@ops hi"), None);
        assert_eq!(
            crate::media::strip_mention_note("[@mentions resolved from the Bot Mode roster]"),
            None
        );
    }

    #[test]
    fn colors_parse_strictly() {
        assert_eq!(parse_color("#3E8E83"), Some(0x3e8e83));
        assert_eq!(parse_color("123"), None);
        assert_eq!(color_text(0x0a0b0c), "#0a0b0c");
    }
}
