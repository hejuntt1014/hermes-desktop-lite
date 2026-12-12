use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::{AppContext, Context, Task, Window, px};
use gpui_component::input::{InputEvent, InputState};
use serde_json::{Value, json};

use crate::{
    i18n::text as tr,
    session::{Session, Summary, string},
    session_activity::{AgentPanel, Kind, Poll, Transcript},
};

use super::{Call, Desktop};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Action {
    Tail,
    Steer,
    Interrupt,
    Kill,
}

impl Action {
    fn kind(self) -> Kind {
        match self {
            Self::Kill => Kind::Processes,
            Self::Tail | Self::Steer | Self::Interrupt => Kind::Agents,
        }
    }

    fn method(self) -> &'static str {
        match self {
            Self::Tail => "subagent.tail",
            Self::Steer => "subagent.steer",
            Self::Interrupt => "subagent.interrupt",
            // process.stop can also stop other jobs and delegations.
            Self::Kill => "process.kill",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    key: String,
    runtime: String,
    profile: String,
    id: String,
}

impl Target {
    pub(super) fn new(key: &str, session: &Session, id: &str) -> Self {
        Self {
            key: key.to_owned(),
            runtime: session.runtime.clone(),
            profile: session.profile.clone(),
            id: id.to_owned(),
        }
    }

    fn matches(&self, session: &Session) -> bool {
        session.runtime == self.runtime && session.profile == self.profile
    }

    fn params(&self, action: Action, instruction: &str) -> Option<Value> {
        let mut params = json!({"session_id": self.runtime, "profile": self.profile});
        if action == Action::Kill {
            params["process_id"] = json!(self.id);
        } else {
            params["subagent_id"] = json!(self.id);
        }
        if action == Action::Steer {
            let text = instruction.trim();
            if text.is_empty() {
                return None;
            }
            params["text"] = json!(text);
        }
        Some(params)
    }

    fn confirmed(&self, action: Action, response: &Value) -> bool {
        match action {
            Action::Tail => false,
            Action::Steer => response["subagent_id"] == self.id && response["status"] == "queued",
            Action::Interrupt => response["subagent_id"] == self.id && response["found"] == true,
            // The already_exited snapshot may omit the process id.
            Action::Kill => {
                (response["session_id"].is_null() || response["session_id"] == self.id)
                    && matches!(string(response, "status"), "killed" | "already_exited")
                    && response["scope_stop_failed"].is_null()
                    && response["process_running"] != true
            }
        }
    }
}

pub(super) struct WorkRequest {
    key: String,
    runtime: String,
    profile: String,
    kind: Kind,
    revision: u64,
}

#[derive(Default)]
pub(super) struct WorkMonitor {
    unavailable: HashSet<Action>,
    pub(super) controls_unavailable: bool,
    pub(super) controls_read_only: bool,
    timer: Option<Task<()>>,
    rosters: HashMap<String, Roster>,
    tail_read: Option<Task<()>>,
    last_tail: Option<(String, Instant)>,
}

#[derive(Default)]
struct Roster {
    poll: Poll,
    sessions: HashSet<String>,
}

impl Desktop {
    pub(super) fn start_work_monitor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.work_monitor.timer.is_some() {
            return;
        }
        self.work_monitor.timer = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if view
                    .update_in(cx, |this, window, cx| {
                        if window.is_window_active() {
                            this.poll_work();
                            this.poll_agent_tail(cx);
                            this.check_open_transcript(false, cx);
                        }
                        this.check_pending_turns();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.poll_work();
    }

    pub(super) fn check_open_transcript(&mut self, changed: bool, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let Some(session) = self.sessions.get(&key) else {
            return;
        };
        if self.out.is_none()
            || !session.attached
            || session.loading
            || session.submitting
            || session.running
            || session.uncertain
            || session.history_rest_unavailable
            || self.history_reads.contains_key(&key)
            || self.work_monitor.tail_read.is_some()
        {
            return;
        }
        let interval = Duration::from_secs(if changed { 2 } else { 20 });
        if self
            .work_monitor
            .last_tail
            .as_ref()
            .is_some_and(|(id, at)| id == &key && at.elapsed() < interval)
        {
            return;
        }
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        let profile = session.profile.clone();
        let runtime = session.runtime.clone();
        let seq = session.seq;
        let id = key.clone();
        self.work_monitor.last_tail = Some((key.clone(), Instant::now()));
        let read = self
            .runtime
            .spawn(async move { gateway.history_page(&id, &profile, 0, 1).await });
        self.work_monitor.tail_read = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |this, cx| {
                this.work_monitor.tail_read = None;
                if let Ok(Ok(page)) = result
                    && this.selected.as_ref() == Some(&key)
                    && !this.history_reads.contains_key(&key)
                    && this.sessions.get(&key).is_some_and(|s| {
                        s.attached
                            && !s.loading
                            && !s.running
                            && !s.submitting
                            && !s.uncertain
                            && s.seq == seq
                            && s.runtime == runtime
                            && !s.history_window.matches_tail(&page)
                    })
                {
                    this.refresh_changed_history(&key, cx);
                }
            });
        }));
    }

    fn check_pending_turns(&mut self) {
        if self.out.is_none() {
            return;
        }
        let probes: Vec<_> =
            self.sessions
                .iter()
                .filter(|(key, s)| {
                    s.attached
                        && !s.loading
                        && !s.submitting
                        && !s.uncertain
                        && s.error.is_none()
                        && (s.running || !s.queued.is_empty() || self.has_followups(key))
                        && s.last_turn_activity
                            .is_none_or(|at| at.elapsed() >= Duration::from_secs(20))
                        && !self.pending.values().any(
                            |call| matches!(call, Call::CheckTurn { key: id, .. } if id == *key),
                        )
                })
                .map(|(key, s)| (key.clone(), s.runtime.clone(), s.profile.clone(), s.seq))
                .collect();
        for (key, runtime, profile, seq) in probes {
            self.sessions.get_mut(&key).unwrap().last_turn_activity = Some(Instant::now());
            self.call(
                "session.active_list",
                json!({"profile": profile, "current_session_id": runtime}),
                Call::CheckTurn { key, runtime, seq },
            );
        }
    }

    pub(super) fn poll_work(&mut self) {
        if self.out.is_none() {
            return;
        }
        self.refresh_controls(false);
        let keys: Vec<_> = self
            .sessions
            .iter()
            .filter(|(key, session)| {
                session.activity.has_work() || self.selected.as_ref() == Some(key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            for kind in Kind::ALL {
                self.refresh_work(&key, kind, false);
            }
        }
        self.refresh_work_roster();
    }

    pub(super) fn refresh_work(&mut self, key: &str, kind: Kind, urgent: bool) {
        if self.out.is_none() {
            return;
        }
        let Some(session) = self
            .sessions
            .get_mut(key)
            .filter(|s| s.attached && !s.loading && !s.runtime.is_empty())
        else {
            return;
        };
        let gap = Duration::from_secs(if urgent {
            1
        } else if session.running || session.activity.has_work() {
            4
        } else {
            15
        });
        if !session.activity.poll(kind).start(gap) {
            return;
        }
        let params = json!({"session_id":session.runtime,"profile":session.profile});
        let request = WorkRequest {
            key: key.to_owned(),
            runtime: session.runtime.clone(),
            profile: session.profile.clone(),
            kind,
            revision: match kind {
                Kind::Processes => session.activity.process_revision,
                Kind::Agents => session.activity.agent_revision,
            },
        };
        if !self.call(kind.method(), params, Call::WorkStatus(request)) {
            self.sessions
                .get_mut(key)
                .unwrap()
                .activity
                .poll(kind)
                .settle(None);
        }
    }

    pub(super) fn supports_work_action(&self, action: Action) -> bool {
        !self.work_monitor.unavailable.contains(&action)
    }

    // Reads may overlap a control request, but never send two controls to the same child.
    pub(super) fn work_pending(&self, target: &Target, action: Action) -> bool {
        self.pending.values().any(|call| {
            matches!(call, Call::WorkAction(other, op) if other == target
                && op.kind() == action.kind() && (*op == Action::Tail) == (action == Action::Tail))
        })
    }

    pub(super) fn toggle_agent(
        &mut self,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| target.matches(s))
        else {
            return;
        };
        let work = &mut session.activity;
        if self.selected.as_ref() != Some(&target.key) || work.running_agent(&target.id).is_none() {
            return;
        }
        if work.expanded_agent.as_ref() == Some(&target.id) {
            work.expanded_agent = None;
        } else {
            work.expanded_agent = Some(target.id.clone());
            work.panels.entry(target.id.clone()).or_insert_with(|| {
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(tr("给子代理补充指令")));
                let target = target.clone();
                let events = cx.subscribe(&input, move |this, _, event, cx| {
                    if let InputEvent::PressEnter { shift: false, .. } = event {
                        this.work_action(&target, Action::Steer, cx);
                    }
                    cx.notify();
                });
                AgentPanel {
                    input,
                    _events: events,
                    scroll: Default::default(),
                    transcript: None,
                    steer_queued: false,
                }
            });
            self.poll_agent_tail(cx);
        }
        if self.following {
            self.sync_list();
        }
        cx.notify();
    }

    pub(super) fn poll_agent_tail(&mut self, cx: &mut Context<Self>) {
        let Some(key) = &self.selected else { return };
        let Some(session) = self.sessions.get(key) else {
            return;
        };
        if let Some(id) = &session.activity.expanded_agent
            && session.activity.agents_open
            && self.active_room().is_none()
        {
            self.work_action(&Target::new(key, session, id), Action::Tail, cx);
        }
    }

    pub(super) fn work_action(&mut self, target: &Target, action: Action, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&target.key)
            || self.out.is_none()
            || !self.supports_work_action(action)
            || self.work_pending(target, action)
        {
            return;
        }
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| target.matches(s) && s.attached && !s.loading && !s.runtime.is_empty())
        else {
            return;
        };
        let work = &mut session.activity;
        let agent = work.running_agent(&target.id);
        let expanded = work.agents_open && work.expanded_agent.as_ref() == Some(&target.id);
        let instruction = match action {
            Action::Kill if work.processes.iter().any(|p| p.id == target.id) => String::new(),
            Action::Interrupt if agent.is_some_and(|a| !a.stop_requested) => String::new(),
            Action::Tail if expanded && agent.is_some() => String::new(),
            Action::Steer
                if expanded && agent.is_some_and(|a| a.accepting_steer && !a.stop_requested) =>
            {
                let Some(panel) = work.panels.get(&target.id) else {
                    return;
                };
                panel.input.read(cx).value().to_string()
            }
            _ => return,
        };
        let Some(params) = target.params(action, &instruction) else {
            return;
        };
        if matches!(action, Action::Steer | Action::Interrupt)
            && let Some(panel) = work.panels.get_mut(&target.id)
        {
            panel.steer_queued = false;
        }
        if !self.call(
            action.method(),
            params,
            Call::WorkAction(target.clone(), action),
        ) {
            self.finish_work_action(target.clone(), action, &Value::Null, None, None, cx);
        }
        if action != Action::Tail {
            cx.notify();
        }
    }

    pub(super) fn finish_work_action(
        &mut self,
        target: Target,
        action: Action,
        response: &Value,
        error: Option<&Value>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| s.attached && target.matches(s))
        else {
            return;
        };
        let unsupported = error.is_some_and(|err| err["code"] == -32601);
        if unsupported {
            self.work_monitor.unavailable.insert(action);
        }
        let panel = session.activity.panels.get_mut(&target.id);
        if action == Action::Tail {
            if let Some(panel) = panel {
                let tail = Transcript::read(response, &target.id);
                if panel.transcript.as_ref() != Some(&tail) {
                    if panel.scroll.max_offset().y + panel.scroll.offset().y <= px(2.) {
                        panel.scroll.scroll_to_bottom();
                    }
                    panel.transcript = Some(tail);
                }
            }
            return;
        }
        if error.is_some() || !target.confirmed(action, response) {
            let message = if unsupported {
                tr("当前网关不支持此操作")
            } else if window.is_none() {
                tr("未收到网关确认")
            } else {
                match action {
                    Action::Steer => tr("子代理未接受指令"),
                    Action::Interrupt => tr("无法停止子代理"),
                    Action::Kill => tr("无法停止后台进程"),
                    Action::Tail => unreachable!(),
                }
            };
            if self.selected.as_ref() == Some(&target.key) {
                self.banner = Some(message.into());
            }
        } else if action == Action::Kill {
            session.activity.process_stopped(&target.id);
        } else if action == Action::Interrupt {
            if let Some(agent) = session
                .activity
                .agents
                .iter_mut()
                .find(|a| a.id == target.id)
            {
                agent.stop_requested = true;
            }
        } else if let Some(panel) = panel {
            if let Some(window) = window
                && panel.input.read(cx).value().trim() == string(response, "text")
            {
                panel
                    .input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            panel.steer_queued = true;
        }
        self.refresh_work(&target.key, action.kind(), true);
    }

    fn refresh_work_roster(&mut self) {
        let profile = self.active_profile().to_owned();
        if profile.is_empty()
            || !self
                .work_monitor
                .rosters
                .entry(profile.clone())
                .or_default()
                .poll
                .start(Duration::from_secs(15))
        {
            return;
        }
        let scope = json!({"profile":profile});
        if !self.call("subagent.roster", scope, Call::WorkRoster(profile.clone())) {
            self.finish_work_roster(&profile, &Value::Null, None);
        }
    }

    pub(super) fn finish_work(
        &mut self,
        request: WorkRequest,
        response: &Value,
        error: Option<&Value>,
    ) {
        let Some(session) = self.sessions.get_mut(&request.key).filter(|session| {
            session.runtime == request.runtime && session.profile == request.profile
        }) else {
            return;
        };
        let activity = &mut session.activity;
        activity.poll(request.kind).settle(error);
        if error.is_none() {
            match request.kind {
                Kind::Processes => activity.replace_processes(response, request.revision),
                Kind::Agents => activity.replace_agents(response, request.revision),
            }
        }
    }

    pub(super) fn finish_work_roster(
        &mut self,
        profile: &str,
        response: &Value,
        error: Option<&Value>,
    ) {
        let Some(roster) = self.work_monitor.rosters.get_mut(profile) else {
            return;
        };
        roster.poll.settle(error);
        if error.is_none()
            && let Some(rows) = response["sessions"].as_array()
        {
            roster.sessions = rows
                .iter()
                .filter(|row| {
                    row["subagents"].as_u64().unwrap_or(0) > 0
                        || row["background"].as_u64().unwrap_or(0) > 0
                })
                .map(|row| string(row, "session_id"))
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }

    pub(super) fn session_has_activity(&self, row: &Summary) -> bool {
        if self.out.is_none() {
            return false;
        }
        if let Some(session) = self.sessions.get(&row.id)
            && session.profile == row.profile
        {
            if session.activity.has_work() {
                return true;
            }
            if self.selected.as_ref() == Some(&row.id)
                && session.activity.agents_read
                && session.activity.processes_read
            {
                return false;
            }
        }
        self.work_monitor
            .rosters
            .get(&row.profile)
            .is_some_and(|roster| {
                roster.sessions.contains(&row.id) || roster.sessions.contains(&row.lineage_root)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            key: "stored".into(),
            runtime: "live".into(),
            profile: "work".into(),
            id: "one".into(),
        }
    }

    #[test]
    fn controls_use_the_live_owner_and_only_the_selected_id() {
        let target = target();
        for action in [Action::Tail, Action::Interrupt] {
            assert_eq!(
                target.params(action, "").unwrap(),
                json!({"session_id":"live","profile":"work","subagent_id":"one"})
            );
        }
        assert!(target.params(Action::Steer, "  ").is_none());
        assert_eq!(
            target.params(Action::Steer, "  focus  ").unwrap(),
            json!({"session_id":"live","profile":"work","subagent_id":"one","text":"focus"})
        );
        assert_eq!(Action::Kill.method(), "process.kill");
        assert_eq!(
            target.params(Action::Kill, "").unwrap(),
            json!({"session_id":"live","profile":"work","process_id":"one"})
        );
    }

    #[test]
    fn rpc_success_alone_does_not_confirm_a_control() {
        let target = target();
        assert!(target.confirmed(
            Action::Steer,
            &json!({"subagent_id":"one","status":"queued"})
        ));
        assert!(!target.confirmed(
            Action::Steer,
            &json!({"subagent_id":"one","status":"rejected"})
        ));
        assert!(!target.confirmed(
            Action::Interrupt,
            &json!({"subagent_id":"one","found":false})
        ));
        assert!(!target.confirmed(
            Action::Interrupt,
            &json!({"subagent_id":"other","found":true})
        ));
        assert!(target.confirmed(
            Action::Interrupt,
            &json!({"subagent_id":"one","found":true})
        ));
        assert!(target.confirmed(Action::Kill, &json!({"status":"killed","session_id":"one"})));
        assert!(target.confirmed(Action::Kill, &json!({"status":"already_exited"})));
        assert!(!target.confirmed(
            Action::Kill,
            &json!({"status":"error","process_running":true})
        ));
        assert!(!target.confirmed(
            Action::Kill,
            &json!({"status":"already_exited","scope_stop_failed":"unit"})
        ));
    }
}
