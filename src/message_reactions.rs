use std::collections::HashMap;

use gpui::{Context, SharedString};
use serde_json::{Value, json};

use super::{Call, Desktop, rpc_error};
use crate::{
    i18n::text as tr,
    media::Message,
    session::{Row, Session, string},
};

pub(super) const QUICK: [&str; 6] = ["❤️", "👍", "👎", "😂", "‼️", "❓"];

#[derive(Clone, Default)]
pub(super) struct Pair {
    pub user: Option<SharedString>,
    pub agent: Option<SharedString>,
}

impl Pair {
    fn toggle(&self, emoji: Option<&'static str>) -> Option<&'static str> {
        emoji.filter(|value| self.user.as_deref() != Some(*value))
    }

    fn parse(list: &Value) -> Option<Self> {
        let mut pair = Self::default();
        for item in list.as_array()? {
            let emoji = item["emoji"].as_str()?.trim();
            if emoji.is_empty() || emoji.contains(char::is_control) || emoji.chars().count() > 32 {
                return None;
            }
            let slot = match string(item, "author") {
                "user" => &mut pair.user,
                "agent" => &mut pair.agent,
                _ => return None,
            };
            *slot = Some(emoji.to_owned().into());
        }
        Some(pair)
    }

    fn from_history(row: &Value) -> Option<(u64, Self)> {
        let id = row["row_id"]
            .as_u64()
            .or_else(|| row["id"].as_u64())
            .filter(|id| *id > 0)?;
        let metadata = &row["display_metadata"];
        let decoded;
        let metadata = if let Some(raw) = metadata.as_str() {
            decoded = serde_json::from_str::<Value>(raw).ok()?;
            &decoded
        } else {
            metadata
        };
        Some((id, Self::parse(&metadata["reactions"])?))
    }
}

#[derive(Default)]
pub(crate) struct Reactions {
    history: HashMap<u64, Pair>,
    // A resume can project stale in-memory metadata. Keep confirmed changes,
    // including empty lists, across transcript rebuilds in this runtime.
    updates: HashMap<u64, (u64, Pair)>,
    serial: u64,
}

impl Reactions {
    pub(crate) fn restore(&mut self, messages: Option<&Vec<Value>>, display: Option<&Vec<Value>>) {
        self.history.clear();
        self.history.extend(
            messages
                .into_iter()
                .chain(display)
                .flatten()
                .filter_map(Pair::from_history),
        );
    }

    pub(crate) fn reset_updates(&mut self) {
        self.updates.clear();
    }

    fn get(&self, id: u64) -> Option<&Pair> {
        self.updates
            .get(&id)
            .map(|(_, pair)| pair)
            .or_else(|| self.history.get(&id))
    }

    fn update(&mut self, id: u64, pair: Pair) {
        self.serial += 1;
        self.updates.insert(id, (self.serial, pair));
    }
}

fn live_message<'a>(row: &'a mut Row, role: &str) -> Option<&'a mut Message> {
    match row {
        Row::User(message) if role == "user" => Some(message),
        Row::Answer(answer) if role == "assistant" => Some(&mut answer.body),
        _ => None,
    }
}

impl Session {
    pub(crate) fn reaction_event(&mut self, payload: &Value) {
        let Some(id) = payload["row_id"].as_u64().filter(|id| *id > 0) else {
            return;
        };
        let Some(pair) = Pair::parse(&payload["reactions"]) else {
            return;
        };
        self.reactions.update(id, pair);

        // An agent can also react several turns back. Never bind an older
        // row (including history outside the loaded page) to the live input.
        let role = string(payload, "role");
        if self.running
            && !self
                .rows
                .iter()
                .chain(&self.live)
                .enumerate()
                .filter_map(|(i, row)| self.display_row_id(i, row))
                .any(|known| known >= id)
            && let Some(message) = self
                .live
                .iter_mut()
                .rev()
                .find_map(|row| live_message(row, role))
            && message.live_row_id.is_none()
        {
            message.live_row_id = Some(id);
        }
    }

    fn reaction_target(&self, key: &str, index: usize) -> Option<Target> {
        let row = self
            .rows
            .get(index)
            .or_else(|| self.live.get(index - self.rows.len()))?;
        let role = match row {
            Row::User(_) => "user",
            Row::Answer(_) => "assistant",
            _ => return None,
        };
        let row_id = self.display_row_id(index, row);
        if row_id.is_none() {
            // Only the newest live bubble can be addressed by role. While an
            // answer streams, the latest saved assistant may be the prior turn.
            let i = index.checked_sub(self.rows.len())?;
            if self.submitting
                || self.uncertain
                || (role == "assistant" && self.running)
                || self.live[i + 1..].iter().any(|row| {
                    matches!(
                        (role, row),
                        ("user", Row::User(_) | Row::Background(_))
                            | ("assistant", Row::Answer(_) | Row::Tool(_))
                    )
                })
            {
                return None;
            }
        }
        Some(Target {
            key: key.to_owned(),
            runtime: self.runtime.clone(),
            profile: self.profile.clone(),
            index,
            generation: self.generation,
            row_id,
            role,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    key: String,
    runtime: String,
    profile: String,
    index: usize,
    generation: u64,
    row_id: Option<u64>,
    role: &'static str,
}

impl Target {
    fn params(&self, emoji: Option<&str>) -> Value {
        let mut params = json!({"session_id": self.runtime, "author": "user", "emoji": emoji});
        if !self.profile.is_empty() {
            params["profile"] = json!(self.profile);
        }
        if let Some(id) = self.row_id {
            params["row_id"] = json!(id);
        } else {
            params["newest_role"] = json!(self.role);
        }
        params
    }

    fn same_message(&self, other: &Self) -> bool {
        self.key == other.key
            && self.runtime == other.runtime
            && self.profile == other.profile
            && self.role == other.role
            && match (self.row_id, other.row_id) {
                (Some(a), Some(b)) => a == b,
                _ => self.index == other.index && self.generation == other.generation,
            }
    }
}

pub(super) struct Request {
    target: Target,
    serial: u64,
    emoji: Option<&'static str>,
}

impl Request {
    fn accept(self, session: &mut Session, response: &Value) -> bool {
        let Some(id) = response["row_id"].as_u64().filter(|id| *id > 0) else {
            return false;
        };
        let Some(mut pair) = Pair::parse(&response["reactions"]) else {
            return false;
        };
        let target = self.target;
        if target.row_id.is_some_and(|expected| expected != id) {
            return false;
        }
        if target.row_id.is_none()
            && session.reaction_target(&target.key, target.index).as_ref() == Some(&target)
            && let Some(message) = live_message(
                &mut session.live[target.index - session.rows.len()],
                target.role,
            )
        {
            message.live_row_id = Some(id);
        }
        // A pushed agent change may have overtaken our response.
        if let Some((serial, current)) = session.reactions.updates.get(&id)
            && *serial > self.serial
        {
            pair.agent.clone_from(&current.agent);
        }
        session.reactions.update(id, pair);
        true
    }
}

impl Desktop {
    pub(super) fn message_reactions(&self, index: usize) -> (Pair, Option<Target>) {
        let Some(key) = self.selected.as_ref() else {
            return Default::default();
        };
        let Some(session) = self.sessions.get(key) else {
            return Default::default();
        };
        let Some(target) = session.reaction_target(key, index) else {
            return Default::default();
        };
        let mut pair = target
            .row_id
            .and_then(|id| session.reactions.get(id))
            .cloned()
            .unwrap_or_default();
        // Use the pending request as the optimistic user slot. Removing it on
        // failure reveals the latest confirmed state, including any pushes.
        for call in self.pending.values() {
            if let Call::React(request) = call
                && request.target.same_message(&target)
            {
                pair.user = request.emoji.map(Into::into);
                return (pair, None);
            }
        }
        let enabled = self.out.is_some()
            && !self.reactions_unavailable
            && self.active_room().is_none()
            && session.attached
            && !session.loading
            && !session.runtime.is_empty();
        (pair, enabled.then_some(target))
    }

    pub(super) fn react(
        &mut self,
        target: &Target,
        emoji: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        let (pair, current) = self.message_reactions(target.index);
        if current.as_ref() != Some(target) {
            return;
        }
        let emoji = pair.toggle(emoji);
        let request = Request {
            target: target.clone(),
            serial: self.sessions[&target.key].reactions.serial,
            emoji,
        };
        if !self.call("message.react", target.params(emoji), Call::React(request)) {
            self.banner = Some(tr("未收到网关确认").into());
        }
        cx.notify();
    }

    pub(super) fn finish_reaction(
        &mut self,
        request: Request,
        response: &Value,
        error: Option<&Value>,
    ) {
        let unsupported = error.is_some_and(|e| e["code"] == -32601);
        self.reactions_unavailable |= unsupported;
        let target = &request.target;
        let selected = self.selected.as_ref() == Some(&target.key);
        let Some(session) = self
            .sessions
            .get_mut(&target.key)
            .filter(|s| s.runtime == target.runtime && s.profile == target.profile)
        else {
            return;
        };
        if error.is_none() && request.accept(session, response) {
            return;
        }
        if selected {
            self.banner = Some(if unsupported {
                tr("当前网关不支持此操作").into()
            } else {
                error
                    .map_or_else(|| tr("未收到网关确认").to_owned(), rpc_error)
                    .into()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let mut session = Session::default();
        session.runtime = "runtime".into();
        session.profile = "work".into();
        session
    }

    #[test]
    fn history_and_requests_use_the_message_id_and_owning_profile() {
        let mut chat = session();
        let rows = vec![
            json!({"id":40, "role":"user", "content":"same", "display_metadata":
                {"reactions":[{"author":"agent","emoji":"👍","at":12.5}]}}),
            json!({"row_id":41, "role":"assistant", "text":"same", "display_metadata":
                json!({"reactions":[{"author":"user","emoji":"❤️","seen":true}]}).to_string()}),
        ];
        chat.replace_history(Some(&rows), None);
        let first = chat.reaction_target("saved", 0).unwrap();
        assert_eq!(
            first.params(Some("😂")),
            json!({
                "session_id":"runtime","profile":"work","row_id":40,"author":"user","emoji":"😂"
            })
        );
        let pair = chat.reactions.get(40).unwrap();
        assert_eq!(pair.agent.as_deref(), Some("👍"));
        assert_eq!(pair.toggle(Some("👍")), Some("👍"));

        let answer = chat.reaction_target("saved", 1).unwrap();
        let pair = chat.reactions.get(41).unwrap();
        assert_eq!(pair.toggle(Some("😂")), Some("😂"));
        assert_eq!(
            answer.params(pair.toggle(Some("❤️"))),
            json!({
                "session_id":"runtime","profile":"work","row_id":41,"author":"user","emoji":null
            })
        );
        assert!(!answer.same_message(&first));
    }

    #[test]
    fn only_newest_live_input_can_resolve_by_role_and_reply_binds_its_id() {
        let mut chat = session();
        chat.running = true;
        chat.live.push(Row::User("first".to_owned().into()));
        chat.live.push(Row::User("second".to_owned().into()));
        assert!(chat.reaction_target("saved", 0).is_none());
        let target = chat.reaction_target("saved", 1).unwrap();
        assert_eq!(
            target.params(Some("👍")),
            json!({
                "session_id":"runtime","profile":"work","newest_role":"user","author":"user","emoji":"👍"
            })
        );
        let request = Request {
            target,
            serial: 0,
            emoji: Some("👍"),
        };
        assert!(request.accept(
            &mut chat,
            &json!({"row_id":42,
            "reactions":[{"author":"user","emoji":"👍"}]})
        ));
        assert_eq!(chat.reaction_target("saved", 1).unwrap().row_id, Some(42));
        chat.apply(&json!({"type":"message.delta","payload":{"text":"unfinished"}}));
        assert!(chat.reaction_target("saved", 2).is_none());
        chat.apply(&json!({"type":"message.complete","payload":{"text":"done",
            "persisted_turn":{"final_assistant_row_id":43}}}));
        assert_eq!(chat.reaction_target("saved", 2).unwrap().row_id, Some(43));
    }

    #[test]
    fn agent_push_survives_a_late_reply_and_stale_history_then_retracts() {
        let mut chat = session();
        chat.running = true;
        chat.live.push(Row::User("hello".to_owned().into()));
        let target = chat.reaction_target("saved", 0).unwrap();
        let request = Request {
            target,
            serial: 0,
            emoji: Some("😂"),
        };
        let mut event = json!({"type":"message.reaction", "session_id":"runtime", "profile":"work",
            "seq":3, "payload":{"role":"user","row_id":8,"reactions":[{"author":"agent","emoji":"🔥"}]}});
        chat.apply(&event);
        assert_eq!(chat.reaction_target("saved", 0).unwrap().row_id, Some(8));
        assert!(request.accept(
            &mut chat,
            &json!({"row_id":8,
            "reactions":[{"author":"user","emoji":"😂"}]})
        ));
        let history = vec![json!({"row_id":8,"role":"user","text":"hello"})];
        chat.replace_history(None, Some(&history));
        let pair = chat.reactions.get(8).unwrap();
        assert_eq!(pair.agent.as_deref(), Some("🔥"));
        assert_eq!(pair.user.as_deref(), Some("😂"));
        event["seq"] = json!(4);
        event["payload"]["reactions"] = json!([]);
        chat.apply(&event);
        chat.replace_history(None, Some(&history));
        let pair = chat.reactions.get(8).unwrap();
        assert!(pair.agent.is_none() && pair.user.is_none());
        assert!(chat.running);
    }

    #[test]
    fn foreign_malformed_and_older_updates_do_not_claim_the_live_input() {
        let mut chat = session();
        chat.replace_history(
            Some(&vec![json!({"id":5,"role":"user","content":"old"})]),
            None,
        );
        chat.running = true;
        chat.live.push(Row::User("new".to_owned().into()));
        let mut event = json!({"type":"message.reaction","session_id":"other","profile":"work",
            "seq":2,"payload":{"role":"user","row_id":6,"reactions":[{"author":"agent","emoji":"🔥"}]}});
        chat.apply(&event);
        event["session_id"] = json!("runtime");
        event["profile"] = json!("other");
        chat.apply(&event);
        assert_eq!(chat.seq, 0);
        event["profile"] = json!("work");
        event["payload"]["row_id"] = json!(5);
        chat.apply(&event);
        event["seq"] = json!(3);
        event["payload"]["reactions"] = json!("bad");
        chat.apply(&event);
        assert_eq!(chat.reactions.get(5).unwrap().agent.as_deref(), Some("🔥"));
        assert!(chat.reactions.get(6).is_none());
        assert_eq!(chat.reaction_target("saved", 1).unwrap().row_id, None);
    }
}
