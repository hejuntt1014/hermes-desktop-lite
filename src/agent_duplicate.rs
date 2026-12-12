//! Clone the source on the gateway. Only the avatar travels through Lite.
use super::*;
use crate::i18n::format_text;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    ReadAvatar,
    Create,
    Configure,
    WriteAvatar,
}

pub(in crate::app) struct Duplicate {
    source: String,
    name: String,
    meta: Value,
    avatar: Option<String>,
    step: Step,
}

fn copy_name(base: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    (2..100).find_map(|n| {
        let suffix = format!("-{n}");
        let mut name: String = base.chars().take(64 - suffix.len()).collect();
        name.push_str(&suffix);
        (valid_profile_name(&name) && !taken(&name)).then_some(name)
    })
}

impl Duplicate {
    fn new(agent: &Agent, name: String) -> Self {
        let title = &agent.title;
        let mut meta = agent.meta.clone();
        // Never inherit the source's conversation, membership or visibility.
        for key in ["chat", "created", "image", "groups", "group", "hidden"] {
            meta.remove(key);
        }
        // Only a stored colour travels with the copy. Its automatic swatch
        // belongs to the new profile name.
        if agent.color.is_none() {
            meta.remove("color");
        }
        let avatar = agent
            .meta
            .get("image")
            .and_then(Value::as_str)
            .filter(|image| image.starts_with("data:image/"))
            .map(str::to_owned);
        let mut meta = Value::Object(meta);
        meta["title"] = json!(format_text!("{title}（副本）", "{title} (copy)"));
        meta["description"] = json!(agent.description);
        Self {
            source: agent.name.clone(),
            name,
            meta,
            avatar,
            step: if agent.has_avatar {
                Step::ReadAvatar
            } else {
                Step::Create
            },
        }
    }

    fn request(&self) -> (&'static str, Value) {
        match self.step {
            Step::ReadAvatar => (
                "profiles.get_asset",
                json!({"name":self.source, "asset":"avatar"}),
            ),
            Step::Create => (
                "profiles.create",
                json!({
                    "name": self.name, "clone_from": self.source,
                    "description": self.meta["description"], "clone_channels":false
                }),
            ),
            Step::Configure => (
                "profiles.configure",
                json!({"name":self.name, "ui_meta":{META_KEY:&self.meta}}),
            ),
            Step::WriteAvatar => (
                "profiles.set_asset",
                json!({"name":self.name, "asset":"avatar", "data":self.avatar}),
            ),
        }
    }

    fn advance(&mut self, wire: &Value) -> Result<bool, &'static str> {
        self.step = match self.step {
            Step::ReadAvatar => {
                let data = string(wire, "data");
                if wire["found"] != true || data.is_empty() {
                    return Err(tr("无法读取原智能体的头像"));
                }
                self.avatar = Some(data.to_owned());
                Step::Create
            }
            Step::Create if wire["ok"] == true && wire["name"] == self.name => Step::Configure,
            Step::Configure
                if wire["applied"]["ui_meta"] == true
                    || (wire["ok"] == true && !wire["applied"].is_object()) =>
            {
                if self.avatar.is_none() {
                    return Ok(false);
                }
                Step::WriteAvatar
            }
            Step::WriteAvatar if wire["ok"] == true => return Ok(false),
            _ => return Err(tr("网关未确认配置档案操作")),
        };
        Ok(true)
    }
}

impl Desktop {
    pub(in crate::app) fn can_duplicate_agent(&self, agent: &Agent) -> bool {
        self.can_organize()
            && !self.agents.create_unsupported
            && !(self.agents.assets_unsupported
                && (agent.has_avatar || agent.meta.get("image").is_some_and(Value::is_string)))
    }

    pub(in crate::app) fn duplicate_agent(
        &mut self,
        source: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(agent) = self
            .agents
            .agent(source)
            .filter(|a| self.can_duplicate_agent(a))
        else {
            return;
        };
        let name = copy_name(source, |name| {
            self.agents.agent(name).is_some()
                || self.profiles.entries.iter().any(|p| p.name == name)
        });
        let copy = name.map(|name| Duplicate::new(agent, name));
        if !self.agents.panel.open {
            self.open_agents(Selection::Agent(source.to_owned()), window, cx);
        }
        self.agents.panel.error = None;
        if let Some(copy) = copy {
            self.send_duplicate(Box::new(copy));
        } else {
            self.agents.panel.error = Some(tr("没有可用的副本名称").into());
        }
        cx.notify();
    }

    fn send_duplicate(&mut self, copy: Box<Duplicate>) {
        let (method, params) = copy.request();
        self.agents.panel.busy =
            self.call(method, params, Call::Agents(AgentCall::Duplicate(copy)));
        if !self.agents.panel.busy {
            self.agents.panel.error = Some(tr("未连接").into());
        }
    }

    pub(super) fn duplicate_reply(
        &mut self,
        mut copy: Box<Duplicate>,
        wire: &Value,
        error: Option<&Value>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if error.is_some_and(|e| e["code"] == -32601) {
            match copy.step {
                Step::Create => self.agents.create_unsupported = true,
                Step::ReadAvatar | Step::WriteAvatar => self.agents.assets_unsupported = true,
                Step::Configure => self.agents.configure_unsupported = true,
            }
        }
        let result = match error {
            Some(error) => Err(rpc_error(error)),
            None => copy.advance(wire).map_err(str::to_owned),
        };
        let created = matches!(copy.step, Step::Configure | Step::WriteAvatar);
        if created {
            self.agents.soul_checked.insert(copy.name.clone());
        }
        if matches!(result, Ok(true)) {
            self.send_duplicate(copy);
            if !self.agents.panel.busy
                && let Some(window) = window
            {
                self.refresh_profile_rosters(window, cx);
            }
            cx.notify();
            return;
        }
        self.agents.panel.busy = false;
        let name = copy.name;
        if created {
            self.agents.avatar_requests.remove(&name);
            if self.agents.panel.open
                && self.agents.panel.selection == Selection::Agent(copy.source.clone())
                && self.agents.panel.agent_form.is_none()
            {
                let fallback = self
                    .agents
                    .agent(&copy.source)
                    .map(|agent| self.agents.detail_model(agent).to_owned())
                    .unwrap_or_default();
                self.agents.panel.selection = Selection::Agent(name.clone());
                self.describe_agent_model(&name, fallback);
            }
        }
        if let Err(reason) = result {
            let message = if created {
                format_text!(
                    "已创建「{name}」，但外观未完整复制。{reason}",
                    "Created “{name}”, but could not copy all appearance settings. {reason}"
                )
            } else {
                reason
            };
            if self.agents.panel.open {
                self.agents.panel.error = Some(message.into());
            } else {
                self.banner = Some(message.into());
            }
        }
        if let Some(window) = window {
            self.refresh_profile_rosters(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_suffix_and_skips_taken_names() {
        let base = "a".repeat(64);
        assert_eq!(
            copy_name(&base, |s| !s.ends_with("-10")).unwrap(),
            format!("{}-10", "a".repeat(61))
        );
        assert!(copy_name("test", |_| true).is_none());
    }

    #[test]
    fn automatic_colour_stays_automatic_on_the_copy() {
        let source = Agent::from_wire(&json!({"name":"default","is_default":true}), 0.).unwrap();
        let mut copy = Duplicate::new(&source, "default-2".into());
        assert!(
            copy.advance(&json!({"ok":true,"name":"default-2"}))
                .unwrap()
        );
        let (_, config) = copy.request();
        assert!(config["ui_meta"][META_KEY].get("color").is_none());
        let duplicate = Agent::from_wire(&config, 0.).unwrap();
        assert_eq!(duplicate.color, None);
        assert_ne!(duplicate.swatch(), source.swatch());
    }

    #[test]
    fn copy_uses_fresh_profile_and_transfers_original_avatar_separately() {
        let agent = Agent::from_wire(
            &json!({
                "name":"work","has_avatar":true,"description":"reports",
                "ui_meta":{"hermes-bots":{"title":"Bob","chat":"private","created":42,
                    "color":"#123456","shape":"circle","groups":["staff"]}}
            }),
            0.,
        )
        .unwrap();
        let mut copy = Duplicate::new(&agent, "work-2".into());
        assert_eq!(copy.request().1["name"], "work");
        assert!(copy.advance(&json!({"found":true,"data":"photo"})).unwrap());
        let (_, create) = copy.request();
        assert_eq!(create["clone_from"], "work");
        assert!(create.get("soul").is_none());
        assert!(copy.advance(&json!({"ok":true,"name":"work-2"})).unwrap());
        let (_, config) = copy.request();
        let look = &config["ui_meta"][META_KEY];
        assert_eq!(look["shape"], "circle");
        assert_eq!(look["color"], "#123456");
        assert!(look["title"].as_str().unwrap().starts_with("Bob"));
        for key in ["chat", "created", "groups", "image"] {
            assert!(look.get(key).is_none());
        }
        assert!(
            copy.advance(&json!({"ok":true,"applied":{"ui_meta":false}}))
                .is_err()
        );
        assert!(copy.advance(&json!({"applied":{"ui_meta":true}})).unwrap());
        assert_eq!(
            copy.request().1,
            json!({"name":"work-2","asset":"avatar","data":"photo"})
        );
        assert!(!copy.advance(&json!({"ok":true})).unwrap());
    }
}
