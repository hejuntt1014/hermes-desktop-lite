//! Roster-only state. Filtering and folding never change the set of agents
//! available to mentions, group membership, or activity notifications.

use super::{Activity, Agent, AgentCall, Call, Desktop, META_KEY, Room, handle, rpc_error, tr};
use crate::settings::BotSection;
use gpui::{Context, SharedString};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Default)]
pub struct Organization {
    pub kind: Kind,
    pub activity: ActivityFilter,
    pub collapsed: HashSet<String>,
    pub error: Option<SharedString>,
    pub(super) stale_poll: bool,
    writes: VecDeque<Value>,
    backfilled: HashSet<String>,
}

impl Organization {
    pub fn saving(&self) -> bool {
        !self.writes.is_empty()
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Agents,
    Rooms,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum ActivityFilter {
    #[default]
    All,
    Active,
    Recent,
    Older,
}

impl ActivityFilter {
    pub fn matches(
        self,
        timestamp: f64,
        now: f64,
        activity: impl FnOnce() -> Option<Activity>,
    ) -> bool {
        let recent = timestamp > 0. && now - timestamp <= 7. * 86400.;
        match self {
            Self::All => true,
            Self::Active => {
                matches!(activity(), Some(Activity::Working | Activity::NeedsYou))
                    || (timestamp > 0. && now - timestamp <= 90.)
            }
            Self::Recent => recent,
            Self::Older => !recent,
        }
    }
}

pub fn needle(query: &str) -> String {
    query
        .trim()
        .strip_prefix('@')
        .unwrap_or(query.trim())
        .to_lowercase()
}

impl Agent {
    pub fn pinned(&self) -> bool {
        self.meta
            .get("pinned")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn screen_auto_open(&self) -> bool {
        self.meta.get("screenAutoOpen") == Some(&Value::Bool(true))
    }

    fn meta_text(&self, key: &str) -> Option<&str> {
        self.meta
            .get(key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn section_id(&self) -> Option<&str> {
        self.meta_text("sectionId")
    }

    pub(super) fn only_roster_meta(&self) -> bool {
        self.meta.keys().all(|key| {
            matches!(
                key.as_str(),
                "pinned" | "sectionId" | "sectionName" | "screenAutoOpen"
            )
        })
    }

    pub fn matches_search(&self, query: &str, taken: bool) -> bool {
        query.is_empty()
            || [
                &self.title,
                &self.name,
                &self.display_name,
                &self.description,
                &self.preview,
                &self.latest_preview,
                &handle(&self.name, taken),
            ]
            .iter()
            .any(|text| text.to_lowercase().contains(query))
            || self
                .meta_text("sectionName")
                .is_some_and(|s| s.to_lowercase().contains(query))
    }

    pub(super) fn roster_time(&self) -> f64 {
        let created = self
            .meta
            .get("created")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        self.latest_session_at.max(created / 1000.)
    }

    pub fn matches_activity(
        &self,
        filter: ActivityFilter,
        now: f64,
        activity: impl FnOnce() -> Option<Activity>,
    ) -> bool {
        // Creation counts for recency, but only sessions and live work count as active.
        let time = if filter == ActivityFilter::Active {
            self.latest_session_at
        } else {
            self.roster_time()
        };
        filter.matches(time, now, activity)
    }

    // Do not synthesize an identity, creation date or appearance for an
    // untouched profile just because the user organized their sidebar.
    fn pin_request(&self) -> Value {
        let mut block = self.meta.clone();
        block.insert("pinned".into(), json!(!self.pinned()));
        self.meta_request(block)
    }

    fn screen_auto_open_request(&self) -> Value {
        let mut block = self.meta.clone();
        block.insert("screenAutoOpen".into(), json!(!self.screen_auto_open()));
        self.meta_request(block)
    }

    fn section_request(&self, section: Option<&BotSection>) -> Value {
        let mut block = self.meta.clone();
        block.insert("sectionId".into(), json!(section.map(|s| &s.id)));
        block.insert("sectionName".into(), json!(section.map(|s| &s.name)));
        self.meta_request(block)
    }
}

impl Room {
    pub fn matches_search(&self, query: &str) -> bool {
        query.is_empty()
            || self.name.to_lowercase().contains(query)
            || self.members.iter().any(|m| {
                [&m.handle, &m.display_name, &m.profile]
                    .iter()
                    .any(|text| text.to_lowercase().contains(query))
            })
    }
}

/// A member can introduce a section created elsewhere. During a remote
/// rename keep our name until all members carrying a name agree.
fn adopt(sections: &mut Vec<BotSection>, agents: &[Agent]) -> bool {
    let mut names = HashMap::new();
    let mut changed = false;
    for agent in agents {
        let (Some(id), Some(name)) = (agent.section_id(), agent.meta_text("sectionName")) else {
            continue;
        };
        let agreed = names.entry(id).or_insert(Some(name));
        if *agreed != Some(name) {
            *agreed = None;
        }
        if !sections.iter().any(|s| s.id == id) {
            sections.push(BotSection {
                id: id.into(),
                name: name.into(),
            });
            changed = true;
        }
    }
    for section in sections {
        if let Some(Some(name)) = names.get(section.id.as_str())
            && section.name != *name
        {
            section.name = (*name).into();
            changed = true;
        }
    }
    changed
}

/// Pinned rows lead the roster even when filed. Unpinning reveals the
/// original section. An unknown section id must never lose a row.
pub enum Band<'a> {
    Pinned,
    Section(&'a BotSection),
    Unassigned,
}

pub fn bands<'a>(
    sections: &'a [BotSection],
    agents: Vec<&'a Agent>,
    filtered: bool,
) -> Vec<(Band<'a>, Vec<&'a Agent>)> {
    let mut pinned = Vec::new();
    let mut loose = Vec::new();
    let mut filed: Vec<_> = sections
        .iter()
        .map(|s| (Band::Section(s), Vec::new()))
        .collect();
    for agent in agents {
        if agent.pinned() && !sections.is_empty() {
            pinned.push(agent);
        } else if let Some(index) = agent
            .section_id()
            .and_then(|id| sections.iter().position(|s| s.id == id))
        {
            filed[index].1.push(agent);
        } else {
            loose.push(agent);
        }
    }
    if filtered {
        filed.retain(|(_, rows)| !rows.is_empty());
    }
    if !pinned.is_empty() {
        filed.insert(0, (Band::Pinned, pinned));
    }
    if !loose.is_empty() {
        filed.push((Band::Unassigned, loose));
    }
    filed
}

#[derive(Clone)]
pub enum SectionEdit {
    Create(Option<String>),
    Rename(String),
    Delete(String),
}

impl Desktop {
    pub fn can_organize(&self) -> bool {
        self.out.is_some()
            && self.agents.ready
            && !self.agents.failed
            && !self.agents.configure_unsupported
            && !self.agents.panel.busy
            && !self.agents.organization.saving()
    }

    pub(super) fn adopt_roster_sections(&mut self, cx: &mut Context<Self>) {
        if adopt(&mut self.settings.bot_sections, &self.agents.roster) {
            self.persist(cx);
        }
        // Older assignments carried just the id. Only a desktop that knows
        // the section can supply the missing name. Avoid retrying every poll.
        if self.can_organize() {
            let mut writes = VecDeque::new();
            for agent in &self.agents.roster {
                if let Some(id) = agent.section_id()
                    && agent.meta_text("sectionName").is_none()
                    && let Some(section) = self.settings.bot_sections.iter().find(|s| s.id == id)
                    && self
                        .agents
                        .organization
                        .backfilled
                        .insert(agent.name.clone())
                {
                    writes.push_back(agent.section_request(Some(section)));
                }
            }
            if !writes.is_empty() {
                self.write_roster(writes, cx);
            }
        }
    }

    pub fn toggle_agent_pin(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.can_organize()
            && let Some(agent) = self.agents.agent(name)
        {
            self.write_roster(VecDeque::from([agent.pin_request()]), cx);
        }
    }

    pub fn toggle_screen_auto_open(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.can_organize()
            && self.agents.screens.supports_auto_open(name)
            && let Some(agent) = self.agents.agent(name)
        {
            self.write_roster(VecDeque::from([agent.screen_auto_open_request()]), cx);
        }
    }

    pub fn file_agent(&mut self, name: &str, id: Option<&str>, cx: &mut Context<Self>) {
        if !self.can_organize() {
            return;
        }
        let Some(agent) = self.agents.agent(name) else {
            return;
        };
        let section = self
            .settings
            .bot_sections
            .iter()
            .find(|s| Some(s.id.as_str()) == id);
        if (id.is_some() && section.is_none())
            || (agent.section_id() == id
                && agent.meta_text("sectionName") == section.map(|s| s.name.as_str()))
        {
            return;
        }
        let request = agent.section_request(section);
        if let Some(id) = id {
            self.agents.organization.collapsed.remove(id);
        }
        self.write_roster(VecDeque::from([request]), cx);
    }

    pub fn move_section(&mut self, id: &str, delta: isize, cx: &mut Context<Self>) {
        let sections = &mut self.settings.bot_sections;
        if let Some(index) = sections.iter().position(|s| s.id == id)
            && let Some(to) = index
                .checked_add_signed(delta)
                .filter(|to| *to < sections.len())
        {
            sections.swap(index, to);
            self.persist(cx);
            cx.notify();
        }
    }

    pub fn edit_section(&mut self, edit: &SectionEdit, name: &str, cx: &mut Context<Self>) -> bool {
        let name = name.trim();
        if !self.can_organize() || (name.is_empty() && !matches!(edit, SectionEdit::Delete(_))) {
            return false;
        }
        let sections = &mut self.settings.bot_sections;
        let writes = match edit {
            SectionEdit::Create(agent) => {
                let section = BotSection {
                    id: format!("sec-{}", uuid::Uuid::new_v4()),
                    name: name.into(),
                };
                let writes = agent
                    .as_deref()
                    .and_then(|n| self.agents.agent(n))
                    .map(|a| a.section_request(Some(&section)))
                    .into_iter()
                    .collect();
                sections.push(section);
                writes
            }
            SectionEdit::Rename(id) | SectionEdit::Delete(id) => {
                let Some(index) = sections.iter().position(|s| s.id == *id) else {
                    return false;
                };
                let target = if matches!(edit, SectionEdit::Delete(_)) {
                    sections.remove(index);
                    self.agents.organization.collapsed.remove(id);
                    None
                } else {
                    sections[index].name = name.into();
                    Some(&sections[index])
                };
                self.agents
                    .roster
                    .iter()
                    .filter(|a| a.section_id() == Some(id))
                    .map(|a| a.section_request(target))
                    .collect()
            }
        };
        self.persist(cx);
        self.write_roster(writes, cx);
        true
    }

    fn write_roster(&mut self, writes: VecDeque<Value>, cx: &mut Context<Self>) {
        self.agents.organization.error = None;
        self.agents.organization.writes = writes;
        self.send_next_roster_write(cx);
    }

    // A rename/delete touches every member, including hidden ones. Serialize
    // writes and ignore any list already in flight so it cannot undo the edit
    // or re-adopt a section halfway through deletion.
    fn send_next_roster_write(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(request) = self.agents.organization.writes.front().cloned() else {
            return;
        };
        self.agents.organization.stale_poll |= self.agents.loading;
        self.agents.panel.busy = self.call(
            "profiles.configure",
            request,
            Call::Agents(AgentCall::Organize),
        );
        if !self.agents.panel.busy {
            self.agents.organization.writes.clear();
            self.agents.organization.error = Some(tr("未连接").into());
        }
    }

    pub(super) fn finish_roster_write(
        &mut self,
        response: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.agents.organization;
        let Some(request) = state.writes.pop_front() else {
            return;
        };
        self.agents.panel.busy = false;
        if error.is_some() || response["applied"]["ui_meta"] != true {
            state.error = Some(
                error
                    .map(rpc_error)
                    .unwrap_or_else(|| tr("智能体列表保存失败，请刷新后重试").into())
                    .into(),
            );
            state.writes.clear();
        } else if let Some(agent) = self
            .agents
            .roster
            .iter_mut()
            .find(|a| request["name"] == a.name)
        {
            agent.meta = request["ui_meta"][META_KEY]
                .as_object()
                .cloned()
                .unwrap_or_default();
            agent.meta_revision = response["applied"]["ui_meta_revisions"][META_KEY].as_u64();
            agent.enlisted = true;
        }
        if state.writes.is_empty() {
            self.load_agents(cx);
            cx.notify();
        } else {
            self.send_next_roster_write(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agents::Agents;
    use crate::settings::Settings;

    fn agent(name: &str, meta: Value) -> Agent {
        Agent::from_wire(
            &json!({
                "name": name, "ui_meta": {META_KEY: meta}, "ui_meta_revisions": {META_KEY: 7}
            }),
            0.,
        )
        .unwrap()
    }

    fn section(id: &str, name: &str) -> BotSection {
        BotSection {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn local_sections_preserve_order_and_ignore_invalid_or_duplicate_records() {
        let settings: Settings = serde_json::from_value(json!({"bot-sections-v1": [
            {"id": "b", "name": " B "}, null, {"id": "", "name": "missing"},
            {"id": "a", "name": "A"}, {"id": " b ", "name": "dup"}
        ]}))
        .unwrap();
        assert_eq!(
            settings.bot_sections,
            [section("b", "B"), section("a", "A")]
        );
        assert_eq!(
            serde_json::to_value(settings).unwrap()["bot-sections-v1"],
            json!([{"id":"b","name":"B"},{"id":"a","name":"A"}])
        );
        let old: Settings = serde_json::from_value(json!({})).unwrap();
        assert!(old.bot_sections.is_empty());
    }

    #[test]
    fn screen_auto_open_is_opt_in_and_preserves_other_agent_preferences() {
        let ops = agent("ops", json!({"pinned":true, "sectionId":"work"}));
        assert!(!ops.screen_auto_open());
        let patch = ops.screen_auto_open_request();
        assert_eq!(patch["ui_meta_expected_revisions"][META_KEY], 7);
        let enabled = agent("ops", patch["ui_meta"][META_KEY].clone());
        assert!(enabled.screen_auto_open());
        assert!(enabled.only_roster_meta());
        assert_eq!(
            enabled.screen_auto_open_request()["ui_meta"][META_KEY],
            json!({"pinned":true, "sectionId":"work", "screenAutoOpen":false})
        );
    }

    #[test]
    fn roster_writes_preserve_foreign_fields_and_protect_first_write() {
        let plain = Agent::from_wire(&json!({"name":"plain","ui_meta_revisions":{}}), 0.).unwrap();
        let pin = plain.pin_request();
        assert_eq!(pin["ui_meta_expected_revisions"][META_KEY], 0);
        assert_eq!(pin["ui_meta"][META_KEY], json!({"pinned":true}));
        assert!(agent("plain", pin["ui_meta"][META_KEY].clone()).only_roster_meta());

        let ops = agent(
            "ops",
            json!({"title":"Ops", "extra":[1], "hidden":true, "pinned":true}),
        );
        let patch = ops.section_request(Some(&section("s", "Team")));
        assert_eq!(patch["ui_meta_expected_revisions"][META_KEY], 7);
        let block = &patch["ui_meta"][META_KEY];
        assert_eq!(
            block,
            &json!({"title":"Ops", "extra":[1], "hidden":true, "pinned":true,
            "sectionId":"s","sectionName":"Team"})
        );
        let filed = agent("ops", block.clone());
        assert_eq!(filed.pin_request()["ui_meta"][META_KEY]["sectionId"], "s");
        assert_eq!(filed.pin_request()["ui_meta"][META_KEY]["pinned"], false);
        let clear = filed.section_request(None);
        assert_eq!(
            clear["ui_meta"][META_KEY],
            json!({"title":"Ops", "extra":[1], "hidden":true,
            "pinned":true, "sectionId":null, "sectionName":null})
        );
    }

    #[test]
    fn adopt_names_only_when_members_agree_and_retain_local_empty_sections() {
        let mut sections = vec![section("empty", "Empty"), section("x", "Local")];
        let mut agents = vec![
            agent("a", json!({"sectionId":"x","sectionName":"Old"})),
            agent("b", json!({"sectionId":"x","sectionName":"New"})),
            agent(
                "c",
                json!({"sectionId":"y","sectionName":"Other","hidden":true}),
            ),
            agent("d", json!({"sectionId":"z"})),
        ];
        assert!(adopt(&mut sections, &agents));
        assert_eq!(
            sections,
            [
                section("empty", "Empty"),
                section("x", "Local"),
                section("y", "Other")
            ]
        );
        agents.remove(0);
        assert!(adopt(&mut sections, &agents));
        assert_eq!(sections[1].name, "New");
        assert!(!adopt(&mut sections, &agents));
    }

    #[test]
    fn pins_lead_without_duplicating_rows_and_unknown_sections_fall_back() {
        let mut agents = Agents::default();
        agents.roster = vec![
            agent("orphan", json!({"sectionId":"gone","created":10000})),
            agent("filed", json!({"sectionId":"x"})),
            agent("pin", json!({"sectionId":"x","pinned":true})),
            agent("hidden", json!({"pinned":true,"hidden":true})),
        ];
        let sections = [section("empty", "Empty"), section("x", "Team")];
        let listed = agents.listed();
        assert_eq!(
            listed.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["pin", "orphan", "filed"]
        );
        let groups = bands(&sections, listed, false);
        assert_eq!(groups.len(), 4);
        assert!(matches!(groups[0].0, Band::Pinned));
        assert!(groups[1].1.is_empty());
        assert_eq!(groups[2].1[0].name, "filed");
        assert!(matches!(groups[3].0, Band::Unassigned));
        assert_eq!(groups[3].1[0].name, "orphan");
        assert_eq!(bands(&sections, agents.listed(), true).len(), 3);
        assert_eq!(agents.hidden()[0].name, "hidden");
    }

    #[test]
    fn search_matches_handles_previews_and_room_members_without_changing_unread_time() {
        let a = Agent::from_wire(
            &json!({"name":"default","display_name":"Desk",
            "canonical_session":{"id":"bot","last_active":5,"preview":"hello"},
            "last_session":{"last_active":300,"preview":"Market report"}}),
            300.,
        )
        .unwrap();
        assert!(a.matches_search(&needle(" @HeRmEs "), false));
        assert!(!a.matches_search(&needle("@hermes"), true));
        assert!(a.matches_search("market", false));
        assert_eq!(a.roster_time(), 300.);
        assert_eq!(a.last_active, 5.);
        let room = Room::from_wire(&json!({"room_id":"r","name":"Research",
            "members":[{"handle":"ops","display_name":"研究助理"}]}))
        .unwrap();
        assert!(room.matches_search(&needle("@OPS")));
        assert!(room.matches_search("助理"));
        assert!(room.matches_search("search"));
        assert!(!room.matches_search("market"));
    }

    #[test]
    fn activity_uses_session_seconds_creation_milliseconds_and_live_status() {
        let now = 700_000.;
        let a = agent("new", json!({"created":700000000}));
        assert!(a.matches_activity(ActivityFilter::Recent, now, || None));
        assert!(!a.matches_activity(ActivityFilter::Active, now, || None));
        assert!(a.matches_activity(ActivityFilter::Active, now, || Some(Activity::Working)));
        assert!(ActivityFilter::Active.matches(now - 60., now, || None));
        assert!(!ActivityFilter::Active.matches(now - 100., now, || Some(Activity::Unread)));
        assert!(ActivityFilter::Recent.matches(now - 604800., now, || None));
        assert!(ActivityFilter::Older.matches(now - 604801., now, || None));
        assert!(ActivityFilter::Older.matches(0., now, || None));
    }
}
