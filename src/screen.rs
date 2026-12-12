//! Agent screens belong to a profile on the current gateway. RPCs take its
//! roster name, while lease and install events carry the opaque profile_key
//! learned from a status snapshot. Never infer either from the active chat.
#[path = "screen/rfb.rs"]
mod rfb;
#[path = "screen/surface.rs"]
mod surface;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use base64::Engine as _;
use gpui::{AppContext, Context, Entity, RenderImage, ScrollHandle, Window};
use gpui_component::input::{InputEvent, InputState};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    Call, Desktop,
    agents::{Agent, Agents, Member, Selection},
    rpc_error,
};
use crate::{
    i18n::text as tr,
    session::{Session, string},
};

const AUTO_OPEN_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Op {
    Status,
    Thumbnail,
    Observe,
    Acquire,
    Release,
    Start,
    Install,
}

impl Op {
    fn method(self) -> &'static str {
        match self {
            Self::Status => "display.status",
            Self::Thumbnail => "display.thumbnail",
            Self::Observe => "display.observe",
            Self::Acquire => "display.lease.acquire",
            Self::Release => "display.lease.release",
            Self::Start => "display.start",
            Self::Install => "display.install",
        }
    }
}

pub(super) struct Request {
    profile: String,
    op: Op,
    id: Uuid,
    viewer_id: Option<String>,
}

impl Request {
    fn params(&self) -> Value {
        let mut params = json!({"profile": self.profile});
        if let Some(viewer_id) = &self.viewer_id {
            params["viewer_id"] = json!(viewer_id);
        }
        params
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Holder {
    Agent,
    Human,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
struct Lease {
    holder: Holder,
    epoch: u64,
    viewer_hash: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Status {
    profile: String,
    profile_key: String,
    lease: Lease,
    pub supported: bool,
    pub running: bool,
    pub installed: bool,
    pub blocker: Option<String>,
    pub install_command: Option<String>,
    placement: Option<String>,
}

impl Status {
    pub fn human(&self) -> bool {
        self.lease.holder == Holder::Human
    }

    fn previewable(&self) -> bool {
        self.supported && self.running && !self.human()
    }

    pub fn action(&self) -> Option<Op> {
        if !self.supported {
            return None;
        }
        if self.running {
            return Some(Op::Observe);
        }
        if self.blocker.is_some() {
            return None;
        }
        if self.installed {
            Some(Op::Start)
        } else if self
            .install_command
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
            && self.placement.as_deref().is_none_or(|p| p == "gateway")
        {
            Some(Op::Install)
        } else {
            None
        }
    }
}

// The id is a capability minted for this attach. Only its hash appears
// in lease events, and a human holder may be a different viewer.
pub(super) struct Control {
    viewer_id: String,
    viewer_hash: String,
    pending: Option<(Op, Uuid)>,
    pub error: Option<String>,
}

impl Control {
    fn new(viewer_id: &str) -> Self {
        Self {
            viewer_id: viewer_id.to_owned(),
            viewer_hash: Sha256::digest(viewer_id.as_bytes())[..6]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            pending: None,
            error: None,
        }
    }

    pub fn action(&self, status: &Status) -> Op {
        if status.human() && status.lease.viewer_hash.as_ref() == Some(&self.viewer_hash) {
            Op::Release
        } else {
            Op::Acquire
        }
    }

    fn interactive(&self, status: &Status) -> bool {
        self.action(status) == Op::Release && !matches!(self.pending, Some((Op::Release, _)))
    }

    fn finish(&mut self, response: &Value, error: Option<&Value>) -> Option<Lease> {
        self.pending = None;
        if let Some(error) = error {
            self.error = (!method_missing(error)).then(|| rpc_error(error));
            return None;
        }
        let lease = Lease::deserialize(&response["lease"]).ok();
        self.error = lease.is_none().then(|| tr("未收到网关确认").into());
        lease
    }
}

pub(super) enum Viewer {
    Connecting(Uuid, u8),
    Live {
        surface: Entity<surface::Surface>,
        control: Control,
    },
    Failed(String),
}

// Match the bridge client's loop guard. A stable attachment starts a new
// budget, while a bridge that keeps evicting watchers gets three retries.
fn eviction_retry(code: Option<u16>, elapsed: Duration, previous: u8) -> Option<u8> {
    if code != Some(4000) {
        return None;
    }
    let count = if elapsed < Duration::from_secs(10) {
        previous + 1
    } else {
        1
    };
    (count <= 3).then_some(count)
}

#[derive(Default)]
pub(super) struct Screen {
    pub viewer: Option<Viewer>,
    pub status: Option<Status>,
    pub error: Option<String>,
    pub log: VecDeque<String>,
    pub scroll: ScrollHandle,
    pub preview: Option<(Arc<RenderImage>, Entity<()>)>,
    visible: bool,
    pending: Option<(Op, Uuid)>,
    // Covers both the RPC and background JPEG decode. A lease change,
    // disconnect or stop invalidates both, including after a quick handback.
    thumbnail: Option<Uuid>,
}

impl Screen {
    pub fn busy(&self, op: Op) -> bool {
        self.pending.is_some_and(|(current, _)| current == op)
    }

    fn clear_preview(&mut self) {
        self.thumbnail = None;
        self.preview = None;
    }

    fn apply_status(&mut self, profile: &str, value: &Value) -> bool {
        let Ok(mut status) = Status::deserialize(value) else {
            return false;
        };
        if status.profile != profile || status.profile_key.is_empty() {
            return false;
        }
        if let Some(current) = &self.status {
            if current.profile_key != status.profile_key {
                return false;
            }
            if current.lease.epoch > status.lease.epoch {
                status.lease = current.lease.clone();
            }
            if current.lease != status.lease || !status.previewable() {
                self.clear_preview();
            }
        }
        if !status.supported || !status.running {
            self.viewer = None;
        }
        if self.busy(Op::Status) || (status.running && self.busy(Op::Start)) {
            self.pending = None;
        }
        if self.status.is_none() || status.running {
            self.error = None;
        }
        self.status = Some(status);
        true
    }

    fn apply_lease(&mut self, lease: Lease) {
        if let Some(status) = &mut self.status
            && lease.epoch > status.lease.epoch
        {
            status.lease = lease;
            self.clear_preview();
        }
    }

    fn install_done(&mut self, profile: &str, payload: &Value) {
        let updated = self.apply_status(profile, &payload["status"]);
        if self.busy(Op::Install) {
            self.pending = None;
            self.error = match payload["code"].as_i64() {
                Some(0) if updated && self.status.as_ref().is_some_and(|s| s.installed) => None,
                Some(-1) => Some(tr("已取消安装").into()),
                _ => Some(tr("安装失败，请查看安装日志。").into()),
            };
        }
    }
}

pub(super) struct Sudo {
    id: Value,
    pub profile: String,
    pub field: Entity<InputState>,
    _events: gpui::Subscription,
}

#[derive(Default)]
pub(super) struct Screens {
    entries: HashMap<String, Screen>,
    // A tool can start before its desktop is running. Track one candidate
    // for Lite's single viewer, independently of the visible previews.
    auto_open: Option<(String, Instant)>,
    last_open_or_close: HashMap<String, Instant>,
    // An initial status RPC may be overtaken by a lease event before we
    // know the key. Keep it only until those first snapshots arrive.
    early_leases: HashMap<String, Lease>,
    missing: HashSet<Op>,
    pub sudo: Option<Sudo>,
}

impl Screens {
    pub fn forget(&mut self, profile: &str) {
        self.entries.remove(profile);
        self.last_open_or_close.remove(profile);
        if self.awaiting_screen(profile) {
            self.auto_open = None;
        }
        if self.sudo.as_ref().is_some_and(|p| p.profile == profile) {
            self.sudo = None;
        }
    }

    pub fn get(&self, profile: &str) -> Option<&Screen> {
        self.entries
            .get(profile)
            .filter(|s| s.visible && self.supports(Op::Status))
    }

    pub fn supports(&self, op: Op) -> bool {
        !self.missing.contains(&op)
    }

    pub fn supports_auto_open(&self, profile: &str) -> bool {
        self.supports(Op::Status)
            && self.supports(Op::Observe)
            && self
                .entries
                .get(profile)
                .and_then(|s| s.status.as_ref())
                .is_none_or(|s| s.supported)
    }

    fn awaiting_screen(&self, profile: &str) -> bool {
        self.auto_open
            .as_ref()
            .is_some_and(|(name, _)| name == profile)
    }

    pub fn dismiss(&mut self, profile: &str, now: Instant) {
        let closed = self
            .entries
            .get_mut(profile)
            .and_then(|s| s.viewer.take())
            .is_some();
        if self.awaiting_screen(profile) {
            self.auto_open = None;
        } else if !closed {
            return;
        }
        self.last_open_or_close.insert(profile.to_owned(), now);
    }

    pub fn can_request(&self, screen: &Screen, op: Op) -> bool {
        if !self.supports(op) {
            return false;
        }
        if op == Op::Thumbnail {
            return screen.viewer.is_none()
                && screen.thumbnail.is_none()
                && screen
                    .status
                    .as_ref()
                    .is_some_and(|s| s.previewable() && !self.awaiting_screen(&s.profile));
        }
        if op == Op::Observe {
            return matches!(screen.viewer, None | Some(Viewer::Failed(_)))
                && screen.status.as_ref().and_then(Status::action) == Some(op);
        }
        if matches!(op, Op::Acquire | Op::Release) {
            return matches!((&screen.viewer, &screen.status),
                (Some(Viewer::Live { control, .. }), Some(status))
                    if control.pending.is_none() && control.action(status) == op
                        && self.supports(Op::Release));
        }
        screen.pending.is_none()
            && (op == Op::Status || screen.status.as_ref().and_then(Status::action) == Some(op))
    }

    fn owner(&self, payload: &Value) -> Option<String> {
        let key = payload["profile_key"].as_str()?;
        self.entries.iter().find_map(|(name, screen)| {
            (screen.status.as_ref()?.profile_key == key).then(|| name.clone())
        })
    }

    fn awaiting_keys(&self) -> bool {
        self.entries
            .values()
            .any(|s| s.status.is_none() && s.busy(Op::Status))
    }

    fn apply_early_lease(&mut self, profile: &str) {
        let Some(screen) = self.entries.get_mut(profile) else {
            return;
        };
        if let Some(status) = &screen.status
            && let Some(lease) = self.early_leases.remove(&status.profile_key)
        {
            screen.apply_lease(lease);
        }
    }
}

impl Agents {
    fn can_auto_open(&self, profile: &str) -> bool {
        self.ready
            && !self.failed
            && !self.configure_unsupported
            && !self.panel.busy
            && (!self.panel.open
                || (self.panel.agent_form.is_none()
                    && matches!(&self.panel.selection, Selection::Agent(name) if name == profile)))
            && self.agent(profile).is_some_and(Agent::screen_auto_open)
            && self.screens.supports_auto_open(profile)
            && self.screens.get(profile).is_none_or(|s| s.viewer.is_none())
    }

    pub(super) fn screen_tool_start(
        &mut self,
        event: &Value,
        session: Option<&Session>,
        now: Instant,
    ) {
        let tool = string(&event["payload"], "name");
        if !(tool.starts_with("computer_use") || tool.starts_with("browser_"))
            || self.screens.auto_open.is_some()
        {
            return;
        }
        let mut profile = string(event, "profile").trim();
        if let Some(session) = session {
            let seq = event["seq"].as_u64().unwrap_or_default();
            let epoch = string(event, "replay_epoch");
            if session.loading
                || (seq > 0 && seq <= session.seq)
                || (!epoch.is_empty() && !session.epoch.is_empty() && epoch != session.epoch)
                || (!profile.is_empty()
                    && !session.profile.is_empty()
                    && profile != session.profile)
            {
                return;
            }
            // Legacy sockets omit the profile. Only the routed session can
            // supply it, even when another chat is selected.
            if profile.is_empty() {
                profile = &session.profile;
            }
        }
        if self.can_auto_open(profile)
            && self
                .screens
                .last_open_or_close
                .get(profile)
                .is_none_or(|last| now.duration_since(*last) >= AUTO_OPEN_COOLDOWN)
        {
            self.screens.auto_open = Some((profile.to_owned(), now));
        }
    }

    fn take_ready_screen(&mut self, now: Instant) -> Option<String> {
        let (profile, since) = self.screens.auto_open.take()?;
        if now.duration_since(since) >= AUTO_OPEN_COOLDOWN || !self.can_auto_open(&profile) {
            return None;
        }
        let screen = self.screens.get(&profile);
        if screen.is_some_and(|s| s.status.as_ref().is_some_and(Status::previewable)) {
            self.screens.last_open_or_close.insert(profile.clone(), now);
            return Some(profile);
        }
        // While the desktop starts, keep polling for at most one cooldown.
        // Never start it ourselves or follow a human into their session.
        if screen.is_none_or(|s| {
            s.error.is_none() && s.status.as_ref().is_none_or(|s| !s.human() && s.installed)
        }) {
            self.screens.auto_open = Some((profile, since));
        }
        None
    }
}

impl Member {
    pub fn local_screen(&self) -> bool {
        let target = &self.wire["target"];
        !self.profile.is_empty()
            && (target.is_null()
                || (target["kind"] == "local" && target["profile"] == self.profile))
    }
}

impl Desktop {
    // Called when rendering, so changing tabs, closing the panel, or editing
    // room membership also stops polling and releases the old GPU images.
    pub(super) fn sync_screens(&mut self, room: Option<&str>, cx: &mut Context<Self>) {
        if self.agents.screens.auto_open.is_some() {
            // Unlike a manual open, never close an editor or move keyboard focus.
            if self.out.is_none()
                || self.settings_open
                || self.palette.open
                || self.files.open
                || self.review.open
                || self.profile_editor.open
                || self.cron.open
                || self.media.is_open()
                || self.session_dialog.is_some()
                || self.session_import.is_some()
                || self.projects.dialog.is_some()
                || self.cwd_picker.is_some()
                || self.queue_editor.is_some()
                || self.rewrite_editor.is_some()
                || self.agents.screens.sudo.is_some()
                || self.control_panel_open()
            {
                self.agents.screens.auto_open = None;
            } else if let Some(profile) = self.agents.take_ready_screen(Instant::now()) {
                self.agents.panel.open = true;
                self.select_agent(&profile, cx);
                self.screen_call(&profile, Op::Observe);
            }
        }
        let agents = &mut self.agents;
        if self.out.is_none() || !agents.ready || !agents.screens.supports(Op::Status) {
            for screen in agents.screens.entries.values_mut() {
                screen.viewer = None;
            }
            return;
        }
        let mut wanted = Vec::new();
        if agents.panel.open {
            if agents.panel.agent_form.is_none()
                && let Selection::Agent(name) = &agents.panel.selection
                && agents.agent(name).is_some()
            {
                wanted.push(name.clone());
            }
        } else if agents.room_ui.overview
            && let Some(room) = room.and_then(|id| agents.room(id))
        {
            for member in &room.members {
                if member.local_screen() && agents.agent(&member.profile).is_some() {
                    wanted.push(member.profile.clone());
                }
            }
        }
        if let Some((profile, _)) = &agents.screens.auto_open
            && !wanted.contains(profile)
        {
            wanted.push(profile.clone());
        }
        agents.screens.entries.retain(|profile, screen| {
            // The same profile may remain visible in the group overview.
            // Only the agent pane owns a live socket.
            if !agents.panel.open || !wanted.contains(profile) {
                screen.viewer = None;
            } else if let Some(Viewer::Live { surface, control }) = &screen.viewer {
                surface.update(cx, |surface, cx| {
                    surface.sync_input(
                        screen
                            .status
                            .as_ref()
                            .is_some_and(|s| control.interactive(s)),
                        cx,
                    )
                });
            }
            if wanted.contains(profile) {
                return true;
            }
            screen.visible = false;
            screen.clear_preview();
            screen.busy(Op::Install) || screen.busy(Op::Start) || !screen.log.is_empty()
        });
        if !agents.screens.early_leases.is_empty() && !agents.screens.awaiting_keys() {
            agents.screens.early_leases.clear();
        }
        for profile in wanted {
            let screen = self
                .agents
                .screens
                .entries
                .entry(profile.clone())
                .or_default();
            if !screen.visible {
                screen.visible = true;
                self.screen_call(&profile, Op::Status);
            }
        }
    }

    pub(super) fn poll_screens(&mut self, refresh_status: bool) {
        let profiles: Vec<_> = self
            .agents
            .screens
            .entries
            .iter()
            .filter(|(_, s)| s.visible)
            .map(|(name, _)| name.clone())
            .collect();
        for profile in profiles {
            if refresh_status || self.agents.screens.awaiting_screen(&profile) {
                self.screen_call(&profile, Op::Status);
            }
            self.screen_call(&profile, Op::Thumbnail);
        }
    }

    pub(super) fn screen_call(&mut self, profile: &str, op: Op) {
        self.request_screen(profile, op, 0);
    }

    pub(super) fn change_screen_control(
        &mut self,
        profile: &str,
        target: gpui::EntityId,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let screens = &self.agents.screens;
        let Some(screen) = screens.get(profile) else {
            return;
        };
        let Some(Viewer::Live { surface, .. }) = &screen.viewer else {
            return;
        };
        // A click from a replaced viewer must never take over on a new ticket.
        if surface.entity_id() != target
            || !surface.read(cx).ready()
            || !screens.can_request(screen, op)
        {
            return;
        }
        if op == Op::Release {
            surface.update(cx, |surface, _| surface.reset_input());
            self.workspace_focus.focus(window, cx);
        } else {
            surface.read(cx).focus.clone().focus(window, cx);
        }
        self.screen_call(profile, op);
        cx.notify();
    }

    fn request_screen(&mut self, profile: &str, op: Op, evictions: u8) {
        let screens = &self.agents.screens;
        let Some(screen) = screens.get(profile) else {
            return;
        };
        if !screens.can_request(screen, op) {
            return;
        }
        let id = Uuid::new_v4();
        let viewer_id = if matches!(op, Op::Acquire | Op::Release) {
            let Some(Viewer::Live { control, .. }) = &screen.viewer else {
                return;
            };
            Some(control.viewer_id.clone())
        } else {
            None
        };
        let request = Request {
            profile: profile.into(),
            op,
            id,
            viewer_id,
        };
        if !self.call(op.method(), request.params(), Call::Screen(request)) {
            return;
        }
        let screen = self.agents.screens.entries.get_mut(profile).unwrap();
        if op == Op::Observe {
            screen.clear_preview();
            screen.viewer = Some(Viewer::Connecting(id, evictions));
        } else if matches!(op, Op::Acquire | Op::Release) {
            if let Some(Viewer::Live { control, .. }) = &mut screen.viewer {
                control.pending = Some((op, id));
                control.error = None;
            }
        } else if op == Op::Thumbnail {
            screen.thumbnail = Some(id);
        } else {
            screen.pending = Some((op, id));
            if op != Op::Status {
                screen.error = None;
                screen.log.clear();
            }
        }
    }

    pub(super) fn screen_response(
        &mut self,
        request: Request,
        response: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let Request {
            profile,
            op,
            id,
            viewer_id,
        } = request;
        let screens = &mut self.agents.screens;
        if matches!(op, Op::Acquire | Op::Release) {
            if error.is_some_and(method_missing) {
                screens.missing.insert(op);
            }
            if let Some(screen) = screens.entries.get_mut(&profile)
                && let Some(Viewer::Live { control, .. }) = &mut screen.viewer
                && control.pending == Some((op, id))
            {
                if let Some(lease) = control.finish(response, error) {
                    screen.apply_lease(lease);
                }
            } else if op == Op::Acquire
                && viewer_id.is_some()
                && error.is_none()
                && screens.supports(Op::Release)
            {
                // The clean socket close may have preceded the acquire.
                // The gateway only releases if this exact viewer still holds.
                let release = Request {
                    profile,
                    op: Op::Release,
                    id,
                    viewer_id,
                };
                self.call(
                    Op::Release.method(),
                    release.params(),
                    Call::Screen(release),
                );
            }
            return;
        }
        let Some(screen) = screens.entries.get_mut(&profile) else {
            return;
        };
        if op == Op::Observe {
            let Some(Viewer::Connecting(current, evictions)) = screen.viewer else {
                return;
            };
            if current != id {
                return;
            }
            if error.is_some_and(method_missing) {
                screens.missing.insert(op);
                screen.viewer = None;
                self.screen_call(&profile, Op::Thumbnail);
                return;
            }
            if let Some(error) = error {
                screen.viewer = Some(Viewer::Failed(rpc_error(error)));
                return;
            }
            let ticket = string(response, "ticket");
            let viewer_id = string(response, "viewer_id");
            if ticket.is_empty()
                || viewer_id.trim().is_empty()
                || response["path"] != "/api/display/ws"
                || !screen.apply_status(&profile, response)
            {
                screen.viewer = Some(Viewer::Failed(tr("未收到网关确认").into()));
                return;
            }
            // The returned snapshot can itself report a stopped desktop.
            if screen.viewer.is_none() {
                return;
            }
            let url = self
                .gateway
                .as_ref()
                .and_then(|gateway| rfb::display_url(gateway.endpoint("api/display/ws"), ticket));
            let Some(url) = url else {
                screen.viewer = Some(Viewer::Failed(tr("连接失败").into()));
                return;
            };
            let surface = surface::Surface::connect(profile, evictions, url, &self.runtime, cx);
            screen.viewer = Some(Viewer::Live {
                surface,
                control: Control::new(viewer_id),
            });
            return;
        }
        if op == Op::Thumbnail {
            if screen.thumbnail != Some(id) {
                return;
            }
            // Null and suppressed are authoritative. Never keep an older
            // frame visible while someone is typing on the desktop.
            if error.is_some_and(method_missing) {
                screens.missing.insert(op);
            }
            let Some(data) = thumbnail_data(response).filter(|_| error.is_none()) else {
                screen.clear_preview();
                return;
            };
            let data = data.to_owned();
            let job = self.runtime.spawn_blocking(move || {
                let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
                crate::media::render_encoded_image(&bytes, 960, 600)
            });
            cx.spawn(async move |view, cx| {
                let image = job.await.ok().and_then(Result::ok);
                let _ = view.update(cx, |this, cx| {
                    if let Some(screen) = this.agents.screens.entries.get_mut(&profile)
                        && screen.thumbnail == Some(id)
                    {
                        screen.thumbnail = None;
                        screen.preview = image.map(|image| {
                            let lifetime = crate::media::image_lifetime(image.clone(), cx);
                            (image, lifetime)
                        });
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        if screen.pending != Some((op, id)) {
            return;
        }
        // The worker can emit log, sudo and even done before the ACK.
        if op == Op::Install
            && error.is_none()
            && response["started"] == true
            && screen
                .status
                .as_ref()
                .is_some_and(|s| response["profile_key"] == s.profile_key)
        {
            return;
        }
        screen.pending = None;
        if op == Op::Install && screens.sudo.as_ref().is_some_and(|p| p.profile == profile) {
            screens.sudo = None;
        }
        if let Some(error) = error {
            if method_missing(error) {
                screens.missing.insert(op);
                return;
            }
            if op == Op::Status {
                screen.clear_preview();
                screen.viewer = None;
                screen.status = None;
            }
            screen.error = Some(rpc_error(error));
        } else if op == Op::Install || !screen.apply_status(&profile, response) {
            screen.error = Some(tr("未收到网关确认").into());
        } else if screen.preview.is_none() {
            screens.apply_early_lease(&profile);
            self.screen_call(&profile, Op::Thumbnail);
        }
    }

    pub(super) fn screen_event(&mut self, kind: &str, payload: &Value) {
        if let Some(profile) = self.agents.screens.event(kind, payload) {
            self.screen_call(&profile, Op::Thumbnail);
        }
    }

    pub(super) fn close_screen(
        &mut self,
        profile: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.screens.dismiss(profile, Instant::now());
        self.screen_call(profile, Op::Thumbnail);
        self.workspace_focus.focus(window, cx);
        cx.notify();
    }
}

fn method_missing(error: &Value) -> bool {
    let message = string(error, "message").to_ascii_lowercase();
    error["code"] == -32601
        || message.contains("method not found")
        || message.contains("method-not-found")
}

fn thumbnail_data(response: &Value) -> Option<&str> {
    string(response, "data_url")
        .strip_prefix("data:image/jpeg;base64,")
        .filter(|s| !s.is_empty() && s.len() <= 4 * 1024 * 1024 && response["suppressed"].is_null())
}

impl Screens {
    // Returns the profile that needs a new preview, if any.
    fn event(&mut self, kind: &str, payload: &Value) -> Option<String> {
        if kind == "request.cancel" {
            if self.sudo.as_ref().is_some_and(|p| p.id == payload["id"]) {
                self.sudo = None;
            }
            return None;
        }
        let profile = if kind == "display.status" {
            string(payload, "profile").to_owned()
        } else if let Some(profile) = self.owner(payload) {
            profile
        } else {
            if kind == "display.lease" && self.awaiting_keys() {
                let key = payload["profile_key"].as_str()?;
                let lease = Lease::deserialize(&payload["lease"]).ok()?;
                if self
                    .early_leases
                    .get(key)
                    .is_none_or(|old| old.epoch < lease.epoch)
                {
                    self.early_leases.insert(key.to_owned(), lease);
                }
            }
            return None;
        };
        let screen = self.entries.get_mut(&profile)?;
        match kind {
            "display.status" => {
                if !screen.apply_status(&profile, payload) {
                    return None;
                }
            }
            "display.lease" => {
                if let Ok(lease) = Lease::deserialize(&payload["lease"]) {
                    screen.apply_lease(lease);
                }
            }
            "display.install.log" => {
                if screen.busy(Op::Install)
                    && let Some(line) = payload["line"].as_str()
                {
                    if screen.log.len() >= 200 {
                        screen.log.pop_front();
                    }
                    screen.log.push_back(line.chars().take(4096).collect());
                    screen.scroll.scroll_to_bottom();
                }
                return None;
            }
            "display.install.done" => {
                screen.install_done(&profile, payload);
                if self.sudo.as_ref().is_some_and(|p| p.profile == profile) {
                    self.sudo = None;
                }
            }
            _ => return None,
        }
        self.apply_early_lease(&profile);
        let screen = self.get(&profile)?;
        (screen.preview.is_none() && screen.status.as_ref().is_some_and(Status::previewable))
            .then_some(profile)
    }
}

impl Desktop {
    pub(super) fn screen_sudo_request(
        &mut self,
        frame: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let screens = &self.agents.screens;
        let id = frame["id"].clone();
        let profile = screens.owner(&frame["params"]).filter(|name| {
            screens.entries[name].busy(Op::Install)
                && string(&frame["params"], "session_id").is_empty()
                && screens.sudo.is_none()
        });
        let Some(profile) = profile else {
            self.send_screen_sudo(id, "");
            return;
        };
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(tr("sudo 密码"))
        });
        let events = cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.answer_screen_sudo(true, window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        self.agents.screens.sudo = Some(Sudo {
            id,
            profile,
            field,
            _events: events,
        });
    }

    fn send_screen_sudo(&self, id: Value, value: &str) {
        if let Some(out) = &self.out {
            let _ = out.send(json!({"jsonrpc":"2.0","id":id,"result":{"value":value}}).into());
        }
    }

    pub(super) fn answer_screen_sudo(
        &mut self,
        submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.agents.screens.sudo.as_ref() else {
            return;
        };
        let value = if submit {
            prompt.field.read(cx).value()
        } else {
            Default::default()
        };
        if submit && value.is_empty() {
            return;
        }
        self.send_screen_sudo(prompt.id.clone(), &value);
        self.agents.screens.sudo = None;
        self.workspace_focus.focus(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agents::Room;

    fn status(installed: bool, running: bool) -> Value {
        json!({
            "profile":"ops", "profile_key":"/homes/ops", "supported":true,
            "installed":installed, "running":running, "install_command":"sudo apt-get install xfce4",
            "lease":{"holder":"agent", "epoch":2}
        })
    }

    fn watching(snapshot: Value) -> Screens {
        let mut screens = Screens::default();
        let screen = screens.entries.entry("ops".into()).or_default();
        screen.visible = true;
        assert!(screen.apply_status("ops", &snapshot));
        screens
    }

    fn roster() -> Agents {
        let mut agents = Agents::default();
        agents.ready = true;
        agents.roster = [
            json!({"name":"ops", "ui_meta":{"hermes-bots":{"screenAutoOpen":true}}}),
            json!({"name":"other"}),
        ]
        .iter()
        .filter_map(|row| Agent::from_wire(row, 0.))
        .collect();
        agents
    }

    fn tool(profile: &str, name: &str) -> Value {
        json!({"type":"tool.start", "profile":profile, "session_id":"s1", "seq":5,
            "payload":{"tool_id":"t", "name":name}})
    }

    #[test]
    fn only_fresh_screen_tools_from_the_opted_in_owner_can_open() {
        let mut agents = roster();
        let now = Instant::now();
        for event in [
            tool("ops", "terminal"),
            tool("ops", "browser"),
            tool("other", "computer_use"),
            tool("unknown", "computer_use"),
            tool("", "browser_navigate"),
        ] {
            agents.screen_tool_start(&event, None, now);
            assert!(agents.screens.auto_open.is_none());
        }
        let mut session = Session::default();
        session.profile = "other".into();
        agents.screen_tool_start(&tool("ops", "computer_use"), Some(&session), now);
        assert!(agents.screens.auto_open.is_none());
        session.profile = "ops".into();
        session.seq = 5;
        let legacy = tool("", "browser_navigate");
        agents.screen_tool_start(&legacy, Some(&session), now);
        assert!(agents.screens.auto_open.is_none());
        session.seq = 4;
        agents.screen_tool_start(&legacy, Some(&session), now);
        assert!(agents.screens.awaiting_screen("ops"));
    }

    #[test]
    fn auto_open_waits_for_a_running_screen_and_respects_a_manual_close() {
        let mut agents = roster();
        agents.screens = watching(status(true, false));
        let now = Instant::now();
        let event = tool("ops", "computer_use");
        agents.screen_tool_start(&event, None, now);
        assert!(agents.take_ready_screen(now).is_none());
        assert!(agents.screens.awaiting_screen("ops"));
        agents.screens.event("display.status", &status(true, true));
        assert_eq!(agents.take_ready_screen(now).as_deref(), Some("ops"));
        agents.screens.entries.get_mut("ops").unwrap().viewer =
            Some(Viewer::Connecting(Uuid::new_v4(), 0));
        let later = now + AUTO_OPEN_COOLDOWN;
        agents.screen_tool_start(&event, None, later);
        assert!(agents.screens.auto_open.is_none());
        agents.screens.dismiss("ops", later);
        agents.screen_tool_start(&event, None, later + Duration::from_secs(1));
        assert!(agents.screens.auto_open.is_none());
        let next = later + AUTO_OPEN_COOLDOWN;
        agents.screen_tool_start(&event, None, next);
        assert_eq!(agents.take_ready_screen(next).as_deref(), Some("ops"));
    }

    #[test]
    fn auto_open_rechecks_the_lease_and_preference_after_status_arrives() {
        let mut agents = roster();
        let now = Instant::now();
        let event = tool("ops", "computer_use");
        agents.screens = watching(status(true, true));
        agents.screen_tool_start(&event, None, now);
        agents.screens.event(
            "display.lease",
            &json!({"profile_key":"/homes/ops","lease":{"holder":"human","epoch":3}}),
        );
        assert!(agents.take_ready_screen(now).is_none());
        assert!(agents.screens.auto_open.is_none());

        agents.screens = watching(status(true, true));
        agents.screen_tool_start(&event, None, now);
        agents.roster[0] = Agent::from_wire(&json!({"name":"ops"}), 0.).unwrap();
        assert!(agents.take_ready_screen(now).is_none());
        assert!(agents.screens.auto_open.is_none());
    }

    #[test]
    fn pending_auto_open_expires_and_never_replaces_another_agent() {
        let mut agents = roster();
        let now = Instant::now();
        let event = tool("ops", "browser_click");
        agents.screen_tool_start(&event, None, now);
        assert!(agents.take_ready_screen(now + AUTO_OPEN_COOLDOWN).is_none());
        assert!(agents.screens.auto_open.is_none());
        agents.screens = watching(status(true, true));
        agents.screen_tool_start(&event, None, now);
        agents.panel.open = true;
        agents.panel.selection = Selection::Agent("other".into());
        assert!(agents.take_ready_screen(now).is_none());
        assert!(agents.screens.auto_open.is_none());
        agents.panel.open = false;
        agents.screens.missing.insert(Op::Observe);
        agents.screen_tool_start(&event, None, now);
        assert!(agents.screens.auto_open.is_none());
    }

    #[test]
    fn peers_cannot_borrow_a_local_screen_with_the_same_name() {
        let room = Room::from_wire(&json!({"room_id":"r","members":[
            {"profile":"ops"},
            {"profile":"ops","target":{"kind":"local","profile":"ops"}},
            {"profile":"ops","target":{"kind":"peer","profile":"ops"}},
            {"profile":"ops","target":{"kind":"local","profile":"other"}},
            {"profile":""}
        ]}))
        .unwrap();
        assert_eq!(
            room.members
                .iter()
                .map(Member::local_screen)
                .collect::<Vec<_>>(),
            [true, true, false, false, false]
        );
    }

    #[test]
    fn lease_before_first_snapshot_is_bound_by_key() {
        let mut screens = Screens::default();
        let screen = screens.entries.entry("ops".into()).or_default();
        screen.visible = true;
        screen.pending = Some((Op::Status, Uuid::new_v4()));
        screens.event(
            "display.lease",
            &json!({"profile_key":"/homes/ops","lease":{"holder":"human","epoch":4}}),
        );
        screens.event(
            "display.lease",
            &json!({"profile_key":"/homes/ops","lease":{"holder":"agent","epoch":3}}),
        );
        assert_eq!(screens.event("display.status", &status(true, true)), None);
        assert!(screens.entries["ops"].status.as_ref().unwrap().human());
    }

    #[test]
    fn lease_and_status_events_invalidate_slow_replies_only_for_the_owner() {
        let mut screens = watching(status(true, true));
        let screen = screens.entries.get_mut("ops").unwrap();
        screen.pending = Some((Op::Status, Uuid::new_v4()));
        screen.thumbnail = Some(Uuid::new_v4());
        let mut takeover = json!({"profile_key":"elsewhere","lease":{"holder":"human","epoch":3}});
        screens.event("display.lease", &takeover);
        assert!(screens.entries["ops"].thumbnail.is_some());
        takeover["profile_key"] = json!("/homes/ops");
        screens.event("display.lease", &takeover);
        assert!(screens.entries["ops"].thumbnail.is_none());
        screens.event("display.status", &status(true, true));
        let screen = &screens.entries["ops"];
        assert!(screen.pending.is_none());
        assert!(screen.status.as_ref().unwrap().human());
        assert!(!screens.can_request(screen, Op::Thumbnail));
        let release = json!({"profile_key":"/homes/ops","lease":{"holder":"agent","epoch":4}});
        assert_eq!(
            screens.event("display.lease", &release).as_deref(),
            Some("ops")
        );
        screens.event("display.lease", &takeover);
        assert!(screens.can_request(&screens.entries["ops"], Op::Thumbnail));
        let mut stopped = status(true, false);
        stopped["profile_key"] = json!("other");
        screens.event("display.status", &stopped);
        assert!(screens.can_request(&screens.entries["ops"], Op::Thumbnail));
        screens.event("display.status", &status(true, false));
        assert!(!screens.can_request(&screens.entries["ops"], Op::Thumbnail));
    }

    #[test]
    fn installation_log_is_bounded_and_completion_unlocks_start() {
        let mut screens = watching(status(false, false));
        assert!(screens.can_request(&screens.entries["ops"], Op::Install));
        screens.entries.get_mut("ops").unwrap().pending = Some((Op::Install, Uuid::new_v4()));
        assert!(!screens.can_request(&screens.entries["ops"], Op::Install));
        for n in 0..201 {
            screens.event(
                "display.install.log",
                &json!({"profile_key":"/homes/ops","line":n.to_string()}),
            );
        }
        screens.event(
            "display.install.log",
            &json!({"profile_key":"other","line":"unrelated"}),
        );
        let log = &screens.entries["ops"].log;
        assert_eq!(log.len(), 200);
        assert_eq!(log[0], "1");
        assert_eq!(log[199], "200");
        screens.event(
            "display.install.done",
            &json!({"profile_key":"/homes/ops","code":0,"status":status(true,false)}),
        );
        let screen = &screens.entries["ops"];
        assert!(screen.error.is_none());
        assert!(screens.can_request(screen, Op::Start));
        assert!(!screens.can_request(screen, Op::Install));
    }

    #[test]
    fn cancelled_install_allows_retry_and_blockers_prevent_host_changes() {
        let mut screens = watching(status(false, false));
        screens.entries.get_mut("ops").unwrap().pending = Some((Op::Install, Uuid::new_v4()));
        screens.event(
            "display.install.done",
            &json!({"profile_key":"/homes/ops","code":-1,"status":status(false,false)}),
        );
        let screen = &screens.entries["ops"];
        assert!(screen.error.is_some());
        assert!(screens.can_request(screen, Op::Install));
        screens.missing.insert(Op::Install);
        assert!(!screens.can_request(&screens.entries["ops"], Op::Install));
        for (field, value, installed) in [
            ("placement", json!("terminal:docker"), false),
            ("install_command", Value::Null, false),
            ("blocker", json!("memory"), true),
            ("supported", json!(false), true),
        ] {
            let mut snapshot = status(installed, false);
            snapshot[field] = value;
            assert_eq!(Status::deserialize(&snapshot).unwrap().action(), None);
        }
    }

    #[test]
    fn control_follows_the_minted_hash_and_newest_lease_only() {
        let mut screens = watching(status(true, true));
        let screen = screens.entries.get_mut("ops").unwrap();
        let mut control = Control::new("srv-viewer-0001");
        let held = json!({"lease":{"holder":"human","epoch":3,"viewer_hash":"db47e2e3bc00"}});
        control.pending = Some((Op::Acquire, Uuid::new_v4()));
        assert!(!control.interactive(screen.status.as_ref().unwrap()));
        screen.apply_lease(control.finish(&held, None).unwrap());
        let status = screen.status.as_ref().unwrap();
        assert!(control.interactive(status));
        assert_eq!(control.action(status), Op::Release);
        assert!(!Control::new("fresh-watcher").interactive(status));

        control.pending = Some((Op::Release, Uuid::new_v4()));
        assert!(!control.interactive(status));
        let released = json!({"lease":{"holder":"agent","epoch":4}});
        screen.apply_lease(control.finish(&released, None).unwrap());
        assert!(!control.interactive(screen.status.as_ref().unwrap()));

        // A takeover event can overtake an acquire response on the RPC socket.
        control.pending = Some((Op::Acquire, Uuid::new_v4()));
        screen.apply_lease(
            Lease::deserialize(&json!({
                "holder":"human","epoch":6,"viewer_hash":"another"
            }))
            .unwrap(),
        );
        screen.apply_lease(control.finish(&held, None).unwrap());
        let status = screen.status.as_ref().unwrap();
        assert_eq!(control.action(status), Op::Acquire);
        assert!(!control.interactive(status));
    }

    #[test]
    fn control_requests_are_scoped_and_watch_uses_a_fresh_identity() {
        let mut request = Request {
            profile: "ops".into(),
            op: Op::Observe,
            id: Uuid::new_v4(),
            viewer_id: None,
        };
        assert_eq!(request.params(), json!({"profile":"ops"}));
        request.viewer_id = Some("minted".into());
        for (op, method) in [
            (Op::Acquire, "display.lease.acquire"),
            (Op::Release, "display.lease.release"),
        ] {
            request.op = op;
            assert_eq!(request.op.method(), method);
            assert_eq!(
                request.params(),
                json!({"profile":"ops","viewer_id":"minted"})
            );
        }
        let mut control = Control::new("minted");
        control.pending = Some((Op::Acquire, request.id));
        assert!(control.finish(&Value::Null, None).is_none());
        assert!(control.pending.is_none());
        assert!(control.error.is_some());
        let missing = json!({"code":-32601});
        assert!(control.finish(&Value::Null, Some(&missing)).is_none());
        assert!(control.error.is_none());
    }

    #[test]
    fn only_control_taken_retries_and_rapid_evictions_stop_after_three() {
        let rapid = Duration::from_secs(9);
        for code in [None, Some(1000), Some(1006), Some(4001)] {
            assert_eq!(eviction_retry(code, rapid, 0), None);
        }
        for previous in 0..3 {
            assert_eq!(
                eviction_retry(Some(4000), rapid, previous),
                Some(previous + 1)
            );
        }
        assert_eq!(eviction_retry(Some(4000), rapid, 3), None);
        assert_eq!(
            eviction_retry(Some(4000), Duration::from_secs(10), 3),
            Some(1)
        );
    }

    #[test]
    fn observing_suspends_previews_and_a_stop_invalidates_the_ticket_request() {
        let mut screens = watching(status(true, true));
        assert!(screens.can_request(&screens.entries["ops"], Op::Observe));
        screens.entries.get_mut("ops").unwrap().viewer =
            Some(Viewer::Connecting(Uuid::new_v4(), 0));
        screens.event("display.status", &status(true, true));
        assert!(!screens.can_request(&screens.entries["ops"], Op::Observe));
        assert!(!screens.can_request(&screens.entries["ops"], Op::Thumbnail));
        screens.event("display.status", &status(true, false));
        assert!(screens.entries["ops"].viewer.is_none());
        assert!(!screens.can_request(&screens.entries["ops"], Op::Observe));
        screens.event("display.status", &status(true, true));
        screens.missing.insert(Op::Observe);
        assert!(!screens.can_request(&screens.entries["ops"], Op::Observe));
        assert!(screens.can_request(&screens.entries["ops"], Op::Thumbnail));
    }

    #[test]
    fn only_unsuppressed_jpeg_data_is_decoded() {
        let mut reply = json!({"data_url":"data:image/jpeg;base64,abcd"});
        assert_eq!(thumbnail_data(&reply), Some("abcd"));
        reply["suppressed"] = json!("human_has_control");
        assert_eq!(thumbnail_data(&reply), None);
        assert_eq!(thumbnail_data(&json!({"data_url":null})), None);
        assert_eq!(
            thumbnail_data(&json!({"data_url":"https://example.com/image"})),
            None
        );
    }
}
