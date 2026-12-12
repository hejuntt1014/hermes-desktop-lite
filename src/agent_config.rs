//! Profile settings staged by the agent editor. These belong to the named
//! profile, independently of the active tab and any per-session overrides.

use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, EntityId, SharedString, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use serde_json::{Value, json};

use super::{Call, Desktop, agents::AgentCall, rpc_error};
use crate::{i18n::text as tr, session::string, settings::ModelChoice};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Skills,
    Toolsets,
    Mcp,
}

impl Section {
    fn key(self) -> &'static str {
        match self {
            Self::Skills => "skills",
            Self::Toolsets => "toolsets",
            Self::Mcp => "mcp_servers",
        }
    }

    fn param(self) -> &'static str {
        match self {
            Self::Skills => "disabled_skills",
            Self::Toolsets => "enabled_toolsets",
            Self::Mcp => "enabled_mcp_servers",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Skills => tr("技能"),
            Self::Toolsets => tr("工具集"),
            Self::Mcp => tr("MCP 服务器"),
        }
    }
}

pub(super) struct Capability {
    pub name: String,
    pub enabled: bool,
    original: bool,
}

pub(super) struct Checklist {
    pub section: Section,
    pub items: Vec<Capability>,
}

impl Checklist {
    fn read(section: Section, snapshot: &Value) -> Option<Self> {
        let rows = snapshot[section.key()].as_array()?;
        let mut items = Vec::new();
        // A save replaces the entire list. Never offer a partial list if
        // we cannot read every entry, even one hidden by the filter.
        for row in rows {
            let name = string(row, "name").trim();
            if name.is_empty() {
                return None;
            }
            let enabled = match row.get("enabled") {
                None if section == Section::Mcp => true,
                value => value?.as_bool()?,
            };
            items.push(Capability {
                name: name.to_owned(),
                enabled,
                original: enabled,
            });
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        items.dedup_by(|a, b| a.name == b.name);
        (!items.is_empty()).then_some(Self { section, items })
    }

    pub fn changed(&self) -> bool {
        self.items.iter().any(|item| item.enabled != item.original)
    }

    fn write(&self, patch: &mut Value) {
        if !self.changed() {
            return;
        }
        let mut names: Vec<_> = self
            .items
            .iter()
            .filter(|item| item.enabled != (self.section == Section::Skills))
            .map(|item| &item.name)
            .collect();
        // Like the official editor, all or none clears the CLI toolset pin.
        if self.section == Section::Toolsets && names.len() == self.items.len() {
            names.clear();
        }
        patch[self.section.param()] = json!(names);
    }
}

pub(super) struct Provider {
    pub slug: String,
    pub label: String,
    pub models: Vec<String>,
    aliases: Vec<String>,
}

impl Provider {
    pub fn matches(&self, provider: &str) -> bool {
        !provider.is_empty()
            && (self.slug == provider || self.aliases.iter().any(|alias| alias == provider))
    }

    fn read(row: &Value) -> Option<Self> {
        let slug = string(row, "slug").trim();
        if slug.is_empty() {
            return None;
        }
        let label = match string(row, "name").trim() {
            "" => slug.to_owned(),
            name if name == slug => slug.to_owned(),
            name => format!("{name} ({slug})"),
        };
        let models = row["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|model| {
                // Older inventories return objects instead of bare IDs.
                [model.as_str(), model["id"].as_str(), model["name"].as_str()]
                    .into_iter()
                    .flatten()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .collect();
        let aliases = row["aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(row["name"].as_str())
            .map(str::to_owned)
            .collect();
        Some(Self {
            slug: slug.to_owned(),
            label,
            models,
            aliases,
        })
    }
}

pub(super) struct ModelFields {
    pub provider: Entity<InputState>,
    pub model: Entity<InputState>,
    pub providers: Arc<[Provider]>,
    original: ModelChoice,
    _changes: Subscription,
}

impl ModelFields {
    fn choice(&self, cx: &App) -> ModelChoice {
        ModelChoice {
            provider: self.provider.read(cx).value().trim().to_owned(),
            id: self.model.read(cx).value().trim().to_owned(),
        }
    }
}

fn write_model(
    patch: &mut Value,
    original: &ModelChoice,
    choice: ModelChoice,
) -> Result<(), &'static str> {
    if choice != *original {
        if choice.provider.is_empty() || choice.id.is_empty() {
            return Err(tr("请同时填写提供商和默认模型"));
        }
        patch["model"] = json!(choice.id);
        patch["provider"] = json!(choice.provider);
    }
    Ok(())
}

pub(super) struct AgentConfig {
    pub model: Option<ModelFields>,
    pub lists: Vec<Checklist>,
    pub filter: Entity<InputState>,
    _changes: Subscription,
}

impl AgentConfig {
    fn read(snapshot: &Value, window: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let mut input = |value: &str, hint, cx: &mut Context<Desktop>| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value.to_owned(), window, cx);
                state
            })
        };
        let filter = input("", tr("搜索技能"), cx);
        let model = snapshot["model"].is_object().then(|| {
            let original = ModelChoice {
                provider: string(&snapshot["model"], "provider").trim().to_owned(),
                id: string(&snapshot["model"], "default").trim().to_owned(),
            };
            let provider = input(&original.provider, tr("提供商"), cx);
            let model = input(&original.id, tr("默认模型"), cx);
            let changes = watch(&provider, cx);
            ModelFields {
                provider,
                model,
                providers: Arc::default(),
                original,
                _changes: changes,
            }
        });
        let lists = [Section::Skills, Section::Toolsets, Section::Mcp]
            .into_iter()
            .filter_map(|section| Checklist::read(section, snapshot))
            .collect();
        Self {
            model,
            lists,
            _changes: watch(&filter, cx),
            filter,
        }
    }

    pub fn write(&self, patch: &mut Value, cx: &App) -> Result<(), &'static str> {
        if let Some(model) = &self.model {
            write_model(patch, &model.original, model.choice(cx))?;
        }
        for list in &self.lists {
            list.write(patch);
        }
        Ok(())
    }
}

fn watch(field: &Entity<InputState>, cx: &mut Context<Desktop>) -> Subscription {
    cx.subscribe(field, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify();
        }
    })
}

pub(super) struct ModelConfirmation {
    pub message: SharedString,
    pub request: Value,
}

fn confirmation(patch: &Value, result: &Value) -> Option<ModelConfirmation> {
    if result["confirm_required"] != true || !patch["model"].is_string() {
        return None;
    }
    let message = string(result, "confirm_message").trim();
    Some(ModelConfirmation {
        message: if message.is_empty() {
            tr("网关要求确认这次模型切换。")
        } else {
            message
        }
        .to_owned()
        .into(),
        request: json!({
            "name": patch["name"], "model": patch["model"], "provider": patch["provider"],
            "confirm_expensive_model": true,
        }),
    })
}

impl Desktop {
    pub(super) fn agent_config_snapshot(
        &mut self,
        id: EntityId,
        result: &Value,
        error: Option<&Value>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.agents.panel;
        let Some(form) = panel
            .agent_form
            .as_mut()
            .filter(|form| form.title.entity_id() == id)
        else {
            return;
        };
        form.loading_config = false;
        cx.notify();
        if let Some(error) = error {
            if error["code"] != -32601 {
                panel.error = Some(rpc_error(error).into());
            }
            return;
        }
        let Some(window) = window else { return };
        let Some(name) = form.editing.clone() else {
            return;
        };
        if result.get("name").is_some_and(|owner| owner != &name) {
            return;
        }
        let config = AgentConfig::read(result, window, cx);
        let need_models = config.model.is_some();
        form.config = Some(config);
        if need_models {
            self.call(
                "model.options",
                json!({"profile": name, "include_unconfigured": true, "explicit_only": false}),
                Call::Agents(AgentCall::EditorModels(id)),
            );
        }
    }

    pub(super) fn agent_model_options(
        &mut self,
        id: EntityId,
        result: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self
            .agents
            .panel
            .agent_form
            .as_mut()
            .filter(|form| form.title.entity_id() == id)
        else {
            return;
        };
        if let Some(rows) = result["providers"].as_array() {
            if let Some(model) = form
                .config
                .as_mut()
                .and_then(|config| config.model.as_mut())
            {
                model.providers = rows.iter().filter_map(Provider::read).collect();
                cx.notify();
            }
            return;
        }
        // Same scoped REST fallback as the session picker, but the agent
        // editor also lists providers that haven't been configured yet.
        let Some(gateway) = self.gateway.clone().filter(|_| self.out.is_some()) else {
            return;
        };
        let Some(profile) = form.editing.clone() else {
            return;
        };
        let read = self.runtime.spawn(async move {
            gateway
                .api(
                    reqwest::Method::GET,
                    "api/model/options",
                    &[
                        ("profile", profile),
                        ("include_unconfigured", "true".into()),
                        ("explicit_only", "false".into()),
                    ],
                    None,
                )
                .await
        });
        cx.spawn(async move |view, cx| {
            if let Ok(Ok(options)) = read.await
                && options["providers"].is_array()
            {
                let _ = view.update(cx, |this, cx| this.agent_model_options(id, &options, cx));
            }
        })
        .detach();
    }
}

// Older gateways omit applied altogether. Once a gateway reports per-section
// results, require an explicit acknowledgement for every section we sent.
fn saved(result: &Value, key: &str) -> bool {
    if result["applied"].is_object() {
        result["applied"][key] == true
    } else {
        result["ok"] == true
    }
}

impl Desktop {
    pub(super) fn save_agent_edit(&mut self, patch: Value) {
        let Some(form) = &self.agents.panel.agent_form else {
            return;
        };
        if self.agents.panel.busy {
            return;
        }
        self.agents.panel.busy = self.call(
            "profiles.configure",
            patch.clone(),
            Call::Agents(AgentCall::SaveEdit(form.title.entity_id(), patch)),
        );
        self.agents.panel.error = (!self.agents.panel.busy).then(|| tr("未连接").into());
    }

    pub(super) fn finish_agent_edit(
        &mut self,
        id: EntityId,
        patch: Value,
        result: &Value,
        error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        self.agents.panel.busy = false;
        self.load_agents(cx);
        cx.notify();
        let name = string(&patch, "name");
        let confirm = confirmation(&patch, result);
        let model_saved = error.is_none()
            && patch["model"].is_string()
            && confirm.is_none()
            && saved(result, "model");
        let choice = ModelChoice {
            id: string(&patch, "model").to_owned(),
            provider: string(&patch, "provider").to_owned(),
        };
        if model_saved {
            if let Some(profile) = self.profiles.entries.iter_mut().find(|p| p.name == name) {
                profile.model = Some(choice.clone());
            }
            self.model_controls.profile_default_changed(name, &choice);
        }
        let panel = &mut self.agents.panel;
        let Some(form) = panel
            .agent_form
            .as_mut()
            .filter(|form| form.title.entity_id() == id)
        else {
            return;
        };
        if let Some(error) = error {
            panel.error = Some(rpc_error(error).into());
            if error["code"] == -32601 {
                panel.agent_form = None;
            }
            return;
        }
        // Keep failures staged and mark successful sections clean. Retrying a
        // failed section must not replay a metadata CAS or replace other lists.
        let mut failed = Vec::new();
        if patch["ui_meta"].is_object() {
            if saved(result, "ui_meta") {
                form.appearance = form.current_appearance(cx);
            } else {
                failed.push(tr("智能体资料"));
            }
        }
        if let Some(config) = &mut form.config {
            if let Some(model) = &mut config.model
                && patch["model"].is_string()
                && confirm.is_none()
            {
                if model_saved {
                    model.original = choice;
                } else {
                    failed.push(tr("默认模型"));
                }
            }
            for list in &mut config.lists {
                if patch.get(list.section.param()).is_some() {
                    if saved(result, list.section.key()) {
                        for item in &mut list.items {
                            item.original = item.enabled;
                        }
                    } else {
                        failed.push(list.section.label());
                    }
                }
            }
        }
        if !failed.is_empty() {
            panel.error = Some(
                crate::i18n::format_text!(
                    "未能保存以下设置：{}",
                    "Could not save {}",
                    failed.join(" · ")
                )
                .into(),
            );
        } else if let Some(confirm) = confirm {
            form.confirmation = Some(confirm);
        } else {
            panel.agent_form = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_lists_replace_their_whole_section() {
        let snapshot = json!({
            "skills":[{"name":"a","enabled":false},{"name":"b","enabled":true}],
            "toolsets":[{"name":"a","enabled":false},{"name":"b","enabled":true},{"name":"c","enabled":true}],
            "mcp_servers":[{"name":"a","enabled":false},{"name":"b"}]
        });
        let mut skills = Checklist::read(Section::Skills, &snapshot).unwrap();
        let mut tools = Checklist::read(Section::Toolsets, &snapshot).unwrap();
        let mut mcp = Checklist::read(Section::Mcp, &snapshot).unwrap();
        let mut patch = json!({"name":"writer"});
        skills.items[0].enabled = true;
        skills.items[0].enabled = false;
        skills.write(&mut patch);
        tools.write(&mut patch);
        mcp.write(&mut patch);
        assert_eq!(patch, json!({"name":"writer"}));

        skills.items[1].enabled = false;
        tools.items[1].enabled = false;
        mcp.items[0].enabled = true;
        skills.write(&mut patch);
        tools.write(&mut patch);
        mcp.write(&mut patch);
        assert_eq!(
            patch,
            json!({
                "name":"writer", "disabled_skills":["a","b"],
                "enabled_toolsets":["c"], "enabled_mcp_servers":["a","b"]
            })
        );
        mcp.items.iter_mut().for_each(|item| item.enabled = false);
        mcp.write(&mut patch);
        assert_eq!(patch["enabled_mcp_servers"], json!([]));
    }

    #[test]
    fn toolset_extremes_restore_platform_defaults() {
        let mut tools = Checklist::read(
            Section::Toolsets,
            &json!({
                "toolsets":[{"name":"a","enabled":true},{"name":"b","enabled":false}]
            }),
        )
        .unwrap();
        for enabled in [true, false] {
            tools
                .items
                .iter_mut()
                .for_each(|item| item.enabled = enabled);
            let mut patch = json!({});
            tools.write(&mut patch);
            assert_eq!(patch, json!({"enabled_toolsets":[]}));
        }
    }

    #[test]
    fn incomplete_sections_are_not_editable() {
        assert!(Checklist::read(Section::Mcp, &json!({})).is_none());
        assert!(
            Checklist::read(
                Section::Skills,
                &json!({
                    "skills":[{"name":"a","enabled":false},{"name":"b"}]
                })
            )
            .is_none()
        );
    }

    #[test]
    fn inventory_supports_aliases_and_legacy_model_rows() {
        let provider = Provider::read(&json!({
            "slug":"demo","name":"Demo","aliases":["legacy"],
            "models":["one",{"id":"two","name":"Two"},{"name":"three"},{}]
        }))
        .unwrap();
        for name in ["demo", "Demo", "legacy"] {
            assert!(provider.matches(name));
        }
        assert_eq!(provider.models, ["one", "two", "three"]);
    }

    #[test]
    fn model_requires_both_fields_and_confirmation_resends_only_the_pin() {
        let original = ModelChoice {
            id: "old".into(),
            provider: "".into(),
        };
        let mut patch = json!({"name":"writer","disabled_skills":["a"]});
        write_model(&mut patch, &original, original.clone()).unwrap();
        assert!(
            write_model(
                &mut patch,
                &original,
                ModelChoice {
                    id: "new".into(),
                    provider: "".into()
                }
            )
            .is_err()
        );
        assert!(patch.get("model").is_none());
        write_model(
            &mut patch,
            &original,
            ModelChoice {
                id: "new".into(),
                provider: "demo".into(),
            },
        )
        .unwrap();
        let result =
            json!({"confirm_required":true,"confirm_message":"Check","applied":{"skills":true}});
        let pending = confirmation(&patch, &result).unwrap();
        assert_eq!(pending.message.as_ref(), "Check");
        assert_eq!(
            pending.request,
            json!({
                "name":"writer","provider":"demo","model":"new","confirm_expensive_model":true
            })
        );
        assert!(saved(&result, "skills"));
        assert!(!saved(&result, "model"));
    }

    #[test]
    fn partial_saves_require_per_section_acknowledgement() {
        let result = json!({"ok":false,"applied":{"ui_meta":true,"toolsets":false}});
        assert!(saved(&result, "ui_meta"));
        assert!(!saved(&result, "toolsets"));
        assert!(!saved(&result, "mcp_servers"));
        assert!(saved(&json!({"ok":true}), "ui_meta"));
        assert!(!saved(&Value::Null, "model"));
    }
}
