use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct TranscriptTimings {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub replies: BTreeMap<u64, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reasoning: BTreeMap<String, u64>,
}

impl TranscriptTimings {
    pub fn is_empty(&self) -> bool {
        self.replies.is_empty() && self.tools.is_empty() && self.reasoning.is_empty()
    }
}

#[derive(Default)]
pub(crate) struct TurnClock {
    turn: Option<Instant>,
    tools: HashMap<String, Instant>,
    reasoning: Option<Instant>,
}

impl TurnClock {
    pub fn start_turn(&mut self, received: Option<Instant>) {
        self.turn = received;
        self.reasoning = None;
        self.tools.clear();
    }

    pub fn finish_turn(&mut self, received: Option<Instant>) -> Option<u64> {
        self.tools.clear();
        elapsed(self.turn.take(), received)
    }

    pub fn start_tool(&mut self, id: &str, received: Option<Instant>) {
        if !id.is_empty()
            && let Some(received) = received
        {
            self.tools.entry(id.to_owned()).or_insert(received);
        }
    }

    pub fn finish_tool(&mut self, id: &str, received: Option<Instant>) -> Option<u64> {
        elapsed(self.tools.remove(id), received)
    }

    pub fn tool_start(&self, id: &str) -> Option<Instant> {
        self.tools.get(id).copied()
    }

    pub fn has_running_tools(&self) -> bool {
        !self.tools.is_empty()
    }

    pub fn start_reasoning(&mut self, received: Option<Instant>) {
        self.reasoning = self.reasoning.or(received);
    }

    pub fn reasoning_start(&self) -> Option<Instant> {
        self.reasoning
    }

    pub fn finish_reasoning(&mut self, received: Option<Instant>) -> Option<u64> {
        elapsed(self.reasoning.take(), received)
    }
}

fn elapsed(start: Option<Instant>, end: Option<Instant>) -> Option<u64> {
    millis(end?.checked_duration_since(start?)?)
}

fn millis(duration: Duration) -> Option<u64> {
    duration.as_millis().try_into().ok()
}

pub(crate) fn tool_duration(payload: &Value) -> Option<u64> {
    millis(Duration::try_from_secs_f64(payload["duration_s"].as_f64()?).ok()?)
}

pub(crate) fn format_duration(milliseconds: u64) -> String {
    if milliseconds < 100 {
        return crate::i18n::format_text!("<0.1 秒", "<0.1 s");
    }
    let seconds = milliseconds as f64 / 1_000.0;
    crate::i18n::format_text!("{seconds:.1} 秒", "{seconds:.1} s")
}

pub(crate) fn format_stopwatch(milliseconds: u64) -> String {
    let seconds = milliseconds / 1_000;
    let hundredths = milliseconds % 1_000 / 10;
    crate::i18n::format_text!("{seconds}.{hundredths:02} 秒", "{seconds}.{hundredths:02} s")
}

pub(crate) fn stopwatch_millis(started: Instant) -> u64 {
    millis(started.elapsed()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod transcript_timing {
    use super::*;
    use crate::{
        session::{Row, Session},
        settings::Settings,
    };
    use serde_json::json;

    #[test]
    fn live_turn_keeps_tool_and_reply_times_by_id_after_refresh_and_restart() {
        let mut session = Session::default();
        let start = Instant::now();
        let mut deliver = |ms, seq, kind, payload: Value| {
            session.apply_received(
                &json!({"type": kind, "seq": seq, "execution_generation": 1, "payload": payload}),
                Some(start + Duration::from_millis(ms)),
            )
        };
        deliver(0, 1, "message.start", json!({"turn_id":"first"}));
        deliver(
            50,
            2,
            "tool.start",
            json!({"tool_id":"a","name":"terminal"}),
        );
        deliver(
            100,
            3,
            "tool.start",
            json!({"tool_id":"b","name":"terminal"}),
        );
        deliver(
            600,
            4,
            "tool.complete",
            json!({"tool_id":"b","name":"terminal","duration_s":0.23}),
        );
        deliver(
            850,
            5,
            "tool.complete",
            json!({"tool_id":"a","name":"terminal"}),
        );
        deliver(
            1_300,
            6,
            "message.complete",
            json!({"text":"Done", "persisted_turn":{"final_assistant_row_id":42}}),
        );

        assert!(matches!(&session.live[0], Row::Tool(tool) if tool.duration == Some(800)));
        assert!(matches!(&session.live[1], Row::Tool(tool) if tool.duration == Some(230)));
        assert!(
            matches!(session.live.last(), Some(Row::Answer(answer)) if answer.duration == Some(1_300))
        );
        let mut settings = Settings::default();
        settings
            .workspaces
            .entry("gateway-a".into())
            .or_default()
            .transcript_timings
            .entry("default".into())
            .or_default()
            .insert(
                "original".into(),
                std::mem::take(&mut session.recorded_timings),
            );
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        session.replace_snapshot(
            &json!({"session_id":"runtime", "messages":[
                {"id":12, "role":"assistant","content":"Done"},
                {"id":42, "role":"assistant","content":"Done"},
                {"role":"tool","tool_call_id":"a","name":"terminal","content":"ok"}
            ]}),
            true,
            false,
        );
        let timings = &restored.workspaces["gateway-a"].transcript_timings["default"]["original"];
        let [Row::Answer(old), Row::Answer(new), Row::Tool(tool)] = session.rows.as_slice() else {
            panic!("the snapshot should contain two replies and a tool");
        };
        assert_eq!(timings.replies.get(&old.stored_id.unwrap()), None);
        assert_eq!(timings.replies.get(&new.stored_id.unwrap()), Some(&1_300));
        assert_eq!(timings.tools.get(&tool.id), Some(&800));
    }

    #[test]
    fn history_recovers_only_the_completed_reply_with_its_prompt() {
        let mut session = Session::default();
        let rows = json!([
            {"role":"assistant","content":"Previous page","timestamp":1.0,"finish_reason":"stop"},
            {"role":"user","content":"Check","timestamp":10.5,"session_id":"a"},
            {"role":"assistant","content":"Checking","timestamp":12.0,"finish_reason":"tool_calls"},
            {"role":"assistant","content":"Done","timestamp":16.75,"session_id":"a","finish_reason":"stop"},
            {"role":"user","content":"Next","timestamp":18.0,"session_id":"a"},
            {"role":"assistant","content":"Another session","timestamp":25.0,"session_id":"b","finish_reason":"stop"}
        ]);
        session.replace_history(rows.as_array(), None);
        let durations: Vec<_> = session.rows.iter().filter_map(|row| match row {
            Row::Answer(answer) => Some(answer.duration),
            _ => None,
        }).collect();
        assert_eq!(durations, [None, None, Some(6250), None]);
    }

    #[test]
    fn replay_uses_gateway_tool_time_without_inventing_elapsed_times() {
        let mut session = Session::default();
        let start = Instant::now();
        session.apply_received(
            &json!({"type":"message.start","seq":1,"payload":{}}),
            Some(start),
        );
        session.apply_received(
            &json!({"type":"tool.start","seq":2,"payload":{"tool_id":"a"}}),
            Some(start),
        );
        session.apply(&json!({"type":"tool.complete","seq":3,"payload":{"tool_id":"a"}}));
        session.apply(
            &json!({"type":"tool.complete","seq":4,"payload":{"tool_id":"b","duration_s":0.4}}),
        );
        session.apply(&json!({"type":"message.complete","seq":5,"payload":{
            "text":"Done", "persisted_turn":{"final_assistant_row_id":42}}}));
        assert!(session.recorded_timings.replies.is_empty());
        assert!(
            matches!(session.live.last(), Some(Row::Answer(answer)) if answer.duration.is_none())
        );
        assert_eq!(
            session.recorded_timings.tools,
            BTreeMap::from([("b".into(), 400)])
        );

        session.apply(&json!({"type":"message.start","seq":6,"payload":{}}));
        session.apply_received(
            &json!({"type":"message.complete","seq":7,"payload":{
                "text":"Next", "persisted_turn":{"final_assistant_row_id":43}}}),
            Some(start + Duration::from_millis(500)),
        );
        assert!(session.recorded_timings.replies.is_empty());
    }
}
