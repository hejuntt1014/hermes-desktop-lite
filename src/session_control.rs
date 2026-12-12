use std::time::{Duration, Instant};

use gpui::{AppContext, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Call, Desktop, rpc_error};
use crate::{
    i18n::text as tr,
    session::{Session, string},
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Status {
    Active,
    Paused,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Goal,
    Loop,
    Heartbeat,
}

impl Kind {
    pub(super) const ALL: [Self; 3] = [Self::Goal, Self::Loop, Self::Heartbeat];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Goal => "goal",
            Self::Loop => "loop",
            Self::Heartbeat => "heartbeat",
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Goal {
    pub status: Status,
    pub title: String,
    pub subgoals: Vec<String>,
    pub turns_used: u64,
    pub max_turns: u64,
    pub created_at: Option<f64>,
    pub paused_reason: Option<String>,
    pub last_reason: Option<String>,
    pub last_verdict: Option<String>,
    pub wait_barrier: Option<Value>,
    #[serde(default)]
    pub contract: Value,
    #[serde(default)]
    pub gates: Vec<Value>,
}

#[derive(Deserialize)]
pub(super) struct Schedule {
    pub status: Status,
    pub prompt: String,
    pub interval_seconds: f64,
    pub created_at: f64,
    pub last_fired_at: f64,
    // Heartbeats have a fire count; loops carry a tick budget and next deadline.
    pub fire_count: Option<u64>,
    pub ticks_fired: Option<u64>,
    pub times: Option<u64>,
    pub max_ticks: Option<u64>,
    pub mode: Option<String>,
    pub next_due_at: Option<f64>,
    pub until: Option<String>,
    pub paused_reason: Option<String>,
    pub last_stop_reason: Option<String>,
    #[serde(default)]
    pub awaiting_response: bool,
    #[serde(default)]
    pub deferred_by_goal: bool,
}

#[derive(Default, Deserialize)]
pub(super) struct Snapshot {
    revision: String,
    pub goal: Option<Goal>,
    #[serde(rename = "loop")]
    pub recurring: Option<Schedule>,
    pub heartbeat: Option<Schedule>,
}

impl Snapshot {
    pub(super) fn status(&self, kind: Kind) -> Option<Status> {
        match kind {
            Kind::Goal => self.goal.as_ref().map(|g| g.status),
            Kind::Loop => self.recurring.as_ref().map(|s| s.status),
            Kind::Heartbeat => self.heartbeat.as_ref().map(|s| s.status),
        }
    }

    pub(super) fn present(&self) -> bool {
        self.goal.is_some() || self.recurring.is_some() || self.heartbeat.is_some()
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    pub(super) snapshot: Snapshot,
    pub(super) expanded: Option<Kind>,
    pub(super) editor: Option<(Entity<InputState>, Subscription)>,
    last_read: Option<Instant>,
    // A revision is a content hash, not an ordered cursor. Count pushes even
    // when they repeat the same hash to fence off older in-flight replies.
    serial: u64,
}

impl Controls {
    fn apply_reply(&mut self, serial: u64, response: &Value) -> bool {
        if self.serial != serial {
            // The event can arrive before the matching action response.
            return response["control"]["revision"] == self.snapshot.revision;
        }
        self.update(response)
    }

    pub(crate) fn update(&mut self, payload: &Value) -> bool {
        let Ok(next) = Snapshot::deserialize(&payload["control"]) else {
            return false;
        };
        self.serial += 1;
        if let Some(previous) = &self.snapshot.goal
            && next
                .goal
                .as_ref()
                .is_none_or(|g| g.created_at != previous.created_at || g.title != previous.title)
        {
            self.editor = None;
            if self.expanded == Some(Kind::Goal) {
                self.expanded = None;
            }
        }
        if self
            .expanded
            .is_some_and(|kind| next.status(kind).is_none())
        {
            self.expanded = None;
        }
        self.snapshot = next;
        true
    }
}

#[derive(Clone)]
pub(super) enum Action {
    Pause(Kind),
    Resume(Kind),
    Clear(Kind),
    Unwait,
    Add(String),
    Remove(usize),
    ClearCriteria,
}

impl Action {
    fn confirmed(&self, state: &Snapshot) -> bool {
        let goal = state.goal.as_ref();
        match self {
            Self::Pause(kind) => state.status(*kind) == Some(Status::Paused),
            Self::Resume(kind) => state.status(*kind) == Some(Status::Active),
            Self::Clear(kind) => state.status(*kind).is_none(),
            Self::Unwait => goal.is_some_and(|g| g.wait_barrier.is_none()),
            Self::Add(text) => {
                goal.is_some_and(|g| g.subgoals.last().is_some_and(|v| v == text.trim()))
            }
            Self::ClearCriteria => goal.is_some_and(|g| g.subgoals.is_empty()),
            // Removal of a missing index returns an RPC error.
            Self::Remove(_) => goal.is_some(),
        }
    }

    fn params(&self, target: &Target) -> Option<Value> {
        let mut params = target.params();
        let action = match self {
            Self::Pause(kind) => format!("{}.pause", kind.name()),
            Self::Resume(kind) => format!("{}.resume", kind.name()),
            Self::Clear(Kind::Loop) => "loop.stop".into(),
            Self::Clear(kind) => format!("{}.clear", kind.name()),
            Self::Unwait => "goal.unwait".into(),
            Self::Add(text) => {
                let text = text.trim();
                if text.is_empty() {
                    return None;
                }
                params["args"] = json!({"text": text});
                "subgoal.add".into()
            }
            Self::Remove(index) => {
                params["args"] = json!({"index": index + 1});
                "subgoal.remove".into()
            }
            Self::ClearCriteria => "subgoal.clear".into(),
        };
        params["action"] = json!(action);
        Some(params)
    }
}

#[derive(Clone)]
pub(super) struct Target {
    key: String,
    runtime: String,
    profile: String,
    revision: String,
}

impl Target {
    pub(super) fn new(key: &str, session: &Session) -> Self {
        Self {
            key: key.to_owned(),
            runtime: session.runtime.clone(),
            profile: session.profile.clone(),
            revision: session.controls.snapshot.revision.clone(),
        }
    }

    fn matches(&self, session: &Session) -> bool {
        session.attached && session.runtime == self.runtime && session.profile == self.profile
    }

    fn params(&self) -> Value {
        let mut params = json!({"session_id": self.runtime});
        if !self.profile.is_empty() {
            params["profile"] = json!(self.profile);
        }
        params
    }

    fn continuation(&self, text: &str, canonical: bool) -> Value {
        let mut params = self.params();
        params["text"] = json!(text);
        params["display_kind"] = json!("hidden");
        params["queued"] = json!(true);
        if canonical {
            params["submission_id"] = json!(uuid::Uuid::new_v4().to_string());
        }
        params
    }
}

enum Operation {
    Read,
    Change(Action),
    Continue,
}

pub(super) struct Request {
    target: Target,
    serial: u64,
    operation: Operation,
}

impl Desktop {
    pub(super) fn control_pending(&self, key: &str, include_reads: bool) -> bool {
        self.pending.values().any(|call| {
            matches!(call, Call::SessionControl(r) if r.target.key == key
                && self.sessions.get(key).is_some_and(|session| r.target.matches(session))
                && (include_reads || !matches!(r.operation, Operation::Read)))
        })
    }

    pub(super) fn refresh_controls(&mut self, attached: bool) {
        let Some(key) = self.selected.as_deref() else {
            return;
        };
        if self.out.is_none()
            || self.work_monitor.controls_unavailable
            || self.control_pending(key, true)
            || self.active_room().is_some()
        {
            return;
        }
        let Some(session) = self
            .sessions
            .get_mut(key)
            .filter(|s| s.attached && !s.loading && !s.runtime.is_empty())
        else {
            return;
        };
        if !attached
            && session
                .controls
                .last_read
                .is_some_and(|t| t.elapsed() < Duration::from_secs(15))
        {
            return;
        }
        session.controls.last_read = Some(Instant::now());
        let target = Target::new(key, session);
        let params = target.params();
        let request = Request {
            target,
            serial: session.controls.serial,
            operation: Operation::Read,
        };
        self.call(
            "session.control.read",
            params,
            Call::SessionControl(request),
        );
    }

    pub(super) fn toggle_control(
        &mut self,
        target: &Target,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected.as_ref() != Some(&target.key) {
            return;
        }
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| target.matches(s))
        else {
            return;
        };
        let controls = &mut session.controls;
        controls.expanded = (controls.expanded != Some(kind)).then_some(kind);
        if controls.expanded == Some(Kind::Goal)
            && controls.editor.is_none()
            && !self.work_monitor.controls_read_only
        {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("添加成功标准")));
            let key = target.key.clone();
            let events = cx.subscribe(&input, move |this, input, event, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event
                    && let Some(session) = this.sessions.get(&key)
                    && session.controls.expanded == Some(Kind::Goal)
                {
                    this.change_control(
                        &Target::new(&key, session),
                        Action::Add(input.read(cx).value().to_string()),
                        cx,
                    );
                }
                cx.notify();
            });
            controls.editor = Some((input, events));
        }
        if self.following {
            self.sync_list();
        }
        cx.notify();
    }

    pub(super) fn change_control(
        &mut self,
        target: &Target,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        if self.selected.as_ref() != Some(&target.key)
            || self.out.is_none()
            || self.work_monitor.controls_unavailable
            || self.work_monitor.controls_read_only
            || self.control_pending(&target.key, false)
        {
            return;
        }
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| target.matches(s) && !s.loading)
        else {
            return;
        };
        let controls = &mut session.controls;
        // In particular, a confirmation dialog must not remove a criterion
        // from a list that changed while the dialog was open.
        if controls.snapshot.revision != target.revision {
            self.banner = Some(tr("会话状态已更新，请重试").into());
            cx.notify();
            return;
        }
        let Some(params) = action.params(target) else {
            return;
        };
        controls.serial += 1;
        let request = Request {
            target: target.clone(),
            serial: controls.serial,
            operation: Operation::Change(action),
        };
        if !self.call("session.control", params, Call::SessionControl(request)) {
            self.banner = Some(tr("未收到网关确认").into());
        }
        cx.notify();
    }

    pub(super) fn finish_control(
        &mut self,
        request: Request,
        response: &Value,
        error: Option<&Value>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Request {
            target,
            serial,
            operation,
        } = request;
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| target.matches(s))
        else {
            return;
        };
        let controls = &mut session.controls;
        let unsupported = error.is_some_and(|e| e["code"] == -32601);
        let selected = self.selected.as_ref() == Some(&target.key);
        match operation {
            Operation::Read => {
                if unsupported {
                    self.work_monitor.controls_unavailable = true;
                } else if error.is_none() {
                    controls.apply_reply(serial, response);
                }
            }
            Operation::Continue => {
                if selected
                    && (error.is_some()
                        || !matches!(
                            string(response, "status"),
                            "streaming" | "started" | "queued"
                        ))
                {
                    self.banner = Some(tr("未能确认目标的下一轮执行").into());
                }
            }
            Operation::Change(action) => {
                if unsupported {
                    self.work_monitor.controls_read_only = true;
                }
                let valid = error.is_none()
                    && controls.apply_reply(serial, response)
                    && action.confirmed(&controls.snapshot)
                    && matches!(string(&response["dispatch"], "type"), "exec" | "send");
                if !valid {
                    controls.last_read = None;
                    if selected {
                        self.banner = Some(if unsupported {
                            tr("当前网关不支持此操作").into()
                        } else {
                            error
                                .map_or_else(|| tr("未收到网关确认").to_owned(), rpc_error)
                                .into()
                        });
                    }
                    return;
                }
                if let Action::Add(text) = &action
                    && let Some((input, _)) = &controls.editor
                    && let Some(window) = window
                    && input.read(cx).value().as_ref() == text
                {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                // Only a direct resume reply can ask for a turn. Never submit
                // from a replayed event or touch the user's composer draft.
                let dispatch = &response["dispatch"];
                if matches!(action, Action::Resume(Kind::Goal)) && dispatch["type"] == "send" {
                    let text = string(dispatch, "message");
                    let params = target.continuation(text, self.canonical);
                    let request = Request {
                        target,
                        serial,
                        operation: Operation::Continue,
                    };
                    if (text.trim().is_empty()
                        || !self.call("prompt.submit", params, Call::SessionControl(request)))
                        && selected
                    {
                        self.banner = Some(tr("未能确认目标的下一轮执行").into());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let mut session = Session::default();
        session.runtime = "live".into();
        session.profile = "work".into();
        session.attached = true;
        session
    }

    fn snapshot() -> Value {
        json!({"control": {
            "revision":"abc", "updated_at":100,
            "goal":{"title":"Ship", "status":"active", "turns_used":2, "max_turns":10,
                "contract":{"verification":"check"}, "subgoals":["build","test"], "gates":[],
                "wait_barrier":{"type":"session","target":"other","reason":"review"}},
            "loop":{"prompt":"check progress", "status":"paused", "mode":"self_paced",
                "interval_seconds":0, "times":5, "ticks_fired":1, "created_at":92, "last_fired_at":100},
            "heartbeat":{"prompt":"report", "status":"active", "interval_seconds":60,
                "created_at":90, "last_fired_at":0, "fire_count":0}
        }})
    }

    #[test]
    fn updates_replace_all_sections_and_fence_late_replies() {
        let mut controls = Controls::default();
        let read = controls.serial;
        assert!(controls.update(&snapshot()));
        let state = &controls.snapshot;
        let goal = state.goal.as_ref().unwrap();
        assert_eq!(goal.subgoals, ["build", "test"]);
        assert_eq!(goal.wait_barrier.as_ref().unwrap()["target"], "other");
        assert!(state.status(Kind::Loop) == Some(Status::Paused));
        assert_eq!(state.heartbeat.as_ref().unwrap().interval_seconds, 60.);
        assert!(Action::Pause(Kind::Loop).confirmed(state));
        assert!(!Action::Resume(Kind::Loop).confirmed(state));
        assert!(!Action::Unwait.confirmed(state));
        assert!(!Action::Clear(Kind::Heartbeat).confirmed(state));
        assert!(Action::Add(" test ".into()).confirmed(state));
        assert!(!controls.update(&json!({"control":{"revision":"bad","goal":false}})));
        assert!(controls.apply_reply(read, &snapshot()));
        let clear = json!({"control":{"revision":"","goal":null,"loop":null,"heartbeat":null}});
        assert!(!controls.apply_reply(read, &clear));
        assert!(controls.snapshot.present());
        controls.expanded = Some(Kind::Goal);
        let pending = controls.serial;
        assert!(controls.update(&clear));
        assert!(!controls.apply_reply(pending, &snapshot()));
        assert!(controls.expanded.is_none());
        assert!(!controls.snapshot.present());
    }

    #[test]
    fn updates_follow_the_live_runtime_profile_and_event_cursor() {
        let mut session = session();
        let mut event = json!({"type":"session.control.update", "session_id":"live",
            "profile":"other", "seq":5, "payload":snapshot()});
        session.apply(&event);
        assert_eq!(session.seq, 0);
        event["profile"] = json!("work");
        event["session_id"] = json!("stale");
        session.apply(&event);
        assert!(!session.controls.snapshot.present());
        event["session_id"] = json!("live");
        session.apply(&event);
        assert!(session.controls.snapshot.present());
        event["seq"] = json!(4);
        event["payload"] =
            json!({"control":{"revision":"","goal":null,"loop":null,"heartbeat":null}});
        session.apply(&event);
        assert!(session.controls.snapshot.present());
        session.replace_snapshot(&json!({"session_id":"new"}), false, false);
        assert!(!session.controls.snapshot.present());
    }

    #[test]
    fn control_intents_use_the_runtime_and_one_based_criteria() {
        let owner = Target::new("stored", &session());
        assert_eq!(
            owner.params(),
            json!({"session_id":"live", "profile":"work"})
        );
        assert!(Action::Add("  ".into()).params(&owner).is_none());
        assert_eq!(
            Action::Add("  test  ".into()).params(&owner).unwrap(),
            json!({"session_id":"live","profile":"work","action":"subgoal.add","args":{"text":"test"}})
        );
        assert_eq!(
            Action::Remove(0).params(&owner).unwrap(),
            json!({"session_id":"live","profile":"work","action":"subgoal.remove","args":{"index":1}})
        );
        for (action, name) in [
            (Action::Pause(Kind::Goal), "goal.pause"),
            (Action::Resume(Kind::Goal), "goal.resume"),
            (Action::Clear(Kind::Goal), "goal.clear"),
            (Action::Unwait, "goal.unwait"),
            (Action::ClearCriteria, "subgoal.clear"),
            (Action::Pause(Kind::Loop), "loop.pause"),
            (Action::Resume(Kind::Loop), "loop.resume"),
            (Action::Clear(Kind::Loop), "loop.stop"),
            (Action::Pause(Kind::Heartbeat), "heartbeat.pause"),
            (Action::Resume(Kind::Heartbeat), "heartbeat.resume"),
            (Action::Clear(Kind::Heartbeat), "heartbeat.clear"),
        ] {
            assert_eq!(
                action.params(&owner).unwrap(),
                json!({"session_id":"live","profile":"work","action":name})
            );
        }
    }

    #[test]
    fn resume_continuation_is_hidden_and_never_steers_a_running_turn() {
        let mut session = session();
        let owner = Target::new("stored", &session);
        let prompt = owner.continuation("continue", true);
        assert_eq!(prompt["display_kind"], "hidden");
        assert_eq!(prompt["queued"], true);
        assert!(prompt["submission_id"].is_string());
        assert!(
            owner
                .continuation("continue", false)
                .get("submission_id")
                .is_none()
        );
        session.apply(&json!({"type":"message.start","payload":prompt}));
        assert!(session.running);
        assert!(session.live.is_empty());
    }
}
