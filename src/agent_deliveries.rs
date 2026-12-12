//! Read-only receipts for requests sent from a Bot Chat to other agents.
use super::{AgentCall, Call, Context, Desktop, Value, json, string, tr};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Queued,
    Claimed,
    Working,
    WaitingOnYou,
    Failed,
}

#[derive(Deserialize)]
pub struct Delivery {
    pub delivery_id: String,
    pub target: String,
    #[serde(default)]
    pub target_handle: String,
    pub state: State,
    pub since: f64,
    #[serde(default)]
    pub preview: String,
    waiting_on: Option<String>,
    reason: Option<String>,
    pub error: Option<String>,
}

impl Delivery {
    pub fn unknown_outcome(&self) -> bool {
        self.state == State::Failed && self.reason.as_deref() == Some("unknown_outcome")
    }

    pub fn label(&self) -> String {
        match self.state {
            State::Queued => tr("排队中"),
            State::Claimed => tr("已接收"),
            State::Working => tr("正在工作"),
            State::WaitingOnYou if self.waiting_on.as_deref() == Some("approval") => {
                tr("等待你审批")
            }
            State::WaitingOnYou => tr("等待你回答"),
            State::Failed if self.unknown_outcome() => tr("结果未知"),
            State::Failed => {
                let reason = self.failure_reason();
                return crate::i18n::format_text!("失败（{reason}）", "Failed ({reason})");
            }
        }
        .to_owned()
    }

    fn failure_reason(&self) -> &str {
        match self.reason.as_deref().unwrap_or_default() {
            "provider_auth_or_access" => tr("模型服务商拒绝了访问请求"),
            "provider_quota_limit" => tr("模型服务额度已用完"),
            "provider_rate_limit" => tr("模型服务请求过于频繁"),
            "provider_server_error" => tr("无法连接模型服务"),
            "missing_config" => tr("尚未配置模型"),
            "model_unavailable" => tr("模型不可用"),
            "context_overflow" => tr("上下文已满"),
            "target_scope_unresolved" => tr("无法读取队友的模型凭据"),
            "runtime_offline" => tr("队友已离线"),
            "queued_expired" => tr("队友未及时接收"),
            "delivery_timeout" => tr("投递超时"),
            "agent_blocked" => tr("智能体已被阻止"),
            "cancelled" => tr("已取消"),
            _ => self
                .error
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| tr("未知错误")),
        }
    }
}

#[derive(Default)]
pub struct Receipts {
    rows: Vec<Delivery>,
    loading: bool,
    pub stale: bool,
}

impl Receipts {
    // Only a successful snapshot for this sender can retire a pending row.
    fn update(&mut self, sender: &str, response: &Value) {
        self.loading = false;
        let Some(rows) = response["deliveries"]
            .as_array()
            .filter(|_| response["sender"] == sender)
        else {
            self.stale = true;
            return;
        };
        self.stale = false;
        self.rows = rows
            .iter()
            .filter_map(|row| Delivery::deserialize(row).ok())
            .filter(|row| {
                !row.delivery_id.is_empty() && !row.target.is_empty() && row.target != sender
            })
            .collect();
    }

    pub fn visible(&self, dismissed: &BTreeSet<String>) -> Vec<&Delivery> {
        self.rows
            .iter()
            .filter(|row| row.state != State::Failed || !dismissed.contains(&row.delivery_id))
            .collect()
    }
}

impl Desktop {
    pub(in crate::app) fn poll_deliveries(&mut self) {
        if self.out.is_none() || !self.agents.ready || self.agents.deliveries_unsupported {
            return;
        }
        let Some(sender) = self
            .selected
            .as_deref()
            .and_then(|id| self.agents.canonical_chat_owner(id))
        else {
            return;
        };
        if self
            .agents
            .deliveries
            .get(sender)
            .is_some_and(|feed| feed.loading)
        {
            return;
        }
        let sender = sender.to_owned();
        if self.call(
            "bot_delivery.list",
            json!({"profile": sender}),
            Call::Agents(AgentCall::Deliveries(sender.clone())),
        ) {
            self.agents.deliveries.entry(sender).or_default().loading = true;
        }
    }

    pub(super) fn finish_deliveries(
        &mut self,
        sender: &str,
        response: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        if error.is_some_and(|e| {
            let message = string(e, "message").to_lowercase();
            e["code"] == -32601
                || message.contains("method not found")
                || message.contains("method-not-found")
        }) {
            self.agents.deliveries_unsupported = true;
            self.agents.deliveries.clear();
            cx.notify();
            return;
        }
        let Some(feed) = self.agents.deliveries.get_mut(sender) else {
            return;
        };
        let had_rows = !feed.rows.is_empty();
        feed.update(
            sender,
            if error.is_none() {
                response
            } else {
                &Value::Null
            },
        );
        if had_rows || !feed.rows.is_empty() {
            cx.notify();
        }
    }

    pub(in crate::app) fn dismiss_delivery(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .workspace_mut()
            .dismissed_deliveries
            .insert(id.to_owned())
        {
            self.persist(cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agents::{Agent, Agents};

    #[test]
    fn only_the_canonical_chat_and_its_tip_own_receipts() {
        let mut agents = Agents::default();
        agents.roster.push(
            Agent::from_wire(
                &json!({
                    "name":"writer", "canonical_session":{"id":"root","resolved_id":"tip"},
                    "last_session":{"id":"ordinary"}
                }),
                0.,
            )
            .unwrap(),
        );
        agents.bot_chats.insert("old-tip".into(), "writer".into());
        assert_eq!(agents.canonical_chat_owner("root"), Some("writer"));
        assert_eq!(agents.canonical_chat_owner("tip"), Some("writer"));
        assert_eq!(agents.canonical_chat_owner("ordinary"), None);
        assert_eq!(agents.canonical_chat_owner("old-tip"), None);
    }

    fn row(id: &str, state: &str) -> Value {
        json!({"delivery_id":id, "target":"reader", "target_handle":"reader",
               "state":state, "since":123.5, "preview":"review"})
    }

    #[test]
    fn only_a_matching_success_can_clear_waits() {
        let mut feed = Receipts::default();
        feed.update(
            "writer",
            &json!({"sender":"writer", "deliveries":[row("1", "working")]}),
        );
        for response in [
            Value::Null,
            json!({"sender":"writer"}),
            json!({"sender":"other","deliveries":[]}),
        ] {
            feed.update("writer", &response);
            assert!(feed.stale);
            assert_eq!(feed.rows[0].target, "reader");
        }
        feed.update("writer", &json!({"sender":"writer","deliveries":[]}));
        assert!(!feed.stale);
        assert!(feed.rows.is_empty());
    }

    #[test]
    fn dismissals_only_hide_failures_and_never_hide_live_prompts() {
        let mut approval = row("2", "waiting_on_you");
        approval["waiting_on"] = json!("approval");
        let mut unknown = row("3", "failed");
        unknown["reason"] = json!("unknown_outcome");
        let mut feed = Receipts::default();
        feed.update(
            "writer",
            &json!({"sender":"writer","deliveries":[
                row("1","failed"), approval, unknown, row("4","waiting_on_you"),
                row("5","claimed"), row("6","queued")
            ]}),
        );
        let rows = feed.visible(&BTreeSet::from(["1".into(), "2".into()]));
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].label(), tr("等待你审批"));
        assert!(rows[1].unknown_outcome());
        assert_eq!(rows[2].label(), tr("等待你回答"));
        assert_eq!(rows[3].label(), tr("已接收"));
        assert_eq!(rows[4].label(), tr("排队中"));
    }

    #[test]
    fn known_failures_use_local_copy_and_unrecognized_codes_fall_back_to_detail() {
        let mut failure = Delivery::deserialize(&row("1", "failed")).unwrap();
        failure.reason = Some("provider_auth_or_access".into());
        failure.error = Some("  Access denied  ".into());
        assert_eq!(failure.failure_reason(), tr("模型服务商拒绝了访问请求"));
        failure.reason = Some("future_code".into());
        assert_eq!(failure.failure_reason(), "Access denied");
        failure.error = None;
        assert_eq!(failure.failure_reason(), tr("未知错误"));
    }
}
