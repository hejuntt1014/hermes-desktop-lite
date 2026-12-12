use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    encode_path,
    gateway::{Gateway, missing_rest_method},
};

const TOOLSETS: &str = "api/tools/toolsets";
const SETUP_ACTION: &str = "tools-post-setup";

#[derive(Deserialize)]
pub(super) struct Toolset {
    pub name: String,
    pub label: Option<String>,
    pub description: Option<String>,
    pub platform: Option<String>,
    pub platform_label: Option<String>,
    pub enabled: bool,
    pub configured: Option<bool>,
    #[serde(default)]
    pub tools: Vec<String>,
}

fn valid_name(name: &str) -> bool {
    !matches!(name.trim(), "" | "." | "..")
        && !name.contains('/')
        && !name.chars().any(char::is_control)
}

impl Toolset {
    pub fn addressable(&self) -> bool {
        valid_name(&self.name)
    }
}

#[derive(Deserialize)]
pub(super) struct Config {
    pub name: String,
    pub has_category: bool,
    #[serde(default)]
    pub providers: Vec<Provider>,
    pub active_provider: Option<String>,
    active_search_backend: Option<String>,
    active_extract_backend: Option<String>,
    #[serde(default)]
    search_via_nous: bool,
    #[serde(default)]
    extract_via_nous: bool,
}

#[derive(Deserialize)]
pub(super) struct Provider {
    pub name: String,
    pub badge: Option<String>,
    pub tag: Option<String>,
    pub status: Option<String>,
    pub auth_detail: Option<String>,
    post_setup: Option<String>,
    #[serde(default)]
    pub env_vars: Vec<EnvVar>,
    #[serde(default)]
    pub alt_env_vars: Vec<EnvVar>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    web_backend: Option<String>,
    managed_nous_feature: Option<String>,
    #[serde(default)]
    is_active: bool,
    #[serde(default)]
    requires_nous_auth: bool,
}

// Never deserialize existing values, previews or defaults into the editor.
#[derive(Deserialize)]
pub(super) struct EnvVar {
    pub key: String,
    pub prompt: Option<String>,
    pub is_set: bool,
}

impl Provider {
    pub fn needs_login(&self) -> bool {
        match self.status.as_deref() {
            Some("needs_auth") => self.auth_detail.as_deref() != Some("not_entitled"),
            Some(_) => false,
            None => self.requires_nous_auth || self.interactive_setup(),
        }
    }

    fn interactive_setup(&self) -> bool {
        matches!(self.post_setup.as_deref(), Some("openai_codex" | "xai_grok" | "xai_oauth"))
    }

    pub fn setup_key(&self) -> Option<&str> {
        // These hooks need an interactive sign-in. The dashboard's setup
        // subprocess has no stdin, so use Lite's provider accounts page.
        self.post_setup.as_deref().filter(|k| !k.is_empty() && !self.interactive_setup())
    }

    pub fn web_choices(&self) -> impl Iterator<Item = &'static str> + '_ {
        ["search", "extract"].into_iter().filter(|c| self.capabilities.iter().any(|s| s == c))
    }
}

impl Config {
    pub fn active(&self, provider: &Provider, capability: Option<&str>) -> bool {
        let (backend, managed) = match capability {
            Some("search") => (&self.active_search_backend, self.search_via_nous),
            Some("extract") => (&self.active_extract_backend, self.extract_via_nous),
            _ => {
                return provider.is_active || self.active_provider.as_ref() == Some(&provider.name);
            }
        };
        // Managed and self-hosted rows can share the same backend identifier.
        if provider.managed_nous_feature.is_some() {
            managed
        } else {
            !managed && provider.is_active && backend.is_some() && backend == &provider.web_backend
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Models {
    provider: Option<String>,
    has_models: bool,
    pub models: Vec<Model>,
    pub current: Option<String>,
    pub default: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Model {
    pub id: String,
    pub display: Option<String>,
    pub strengths: Option<String>,
    pub speed: Option<String>,
    pub price: Option<String>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Op {
    List,
    Toggle,
    Config,
    Models,
    Provider,
    Model,
    Env,
    Setup,
}

pub(super) enum Action {
    List,
    Toggle(bool),
    Config,
    Models(String),
    Provider(String, Option<&'static str>),
    Model(String, String),
    Env(String, String),
    Setup(String),
}

pub(super) enum Reply {
    List(Vec<Toolset>),
    Toggled { enabled: bool, setup_started: bool },
    Config(Config),
    Models(Option<Models>),
    SelectedModel(String),
    Saved { needs_auth: bool },
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Missing,
    Failed,
    Unconfirmed,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        if missing_rest_method(&error) { Self::Missing } else { Self::Failed }
    }
}

struct Request {
    method: Method,
    path: String,
    query: Vec<(&'static str, String)>,
    body: Option<Value>,
}

impl Action {
    pub fn op(&self) -> Op {
        match self {
            Self::List => Op::List,
            Self::Toggle(_) => Op::Toggle,
            Self::Config => Op::Config,
            Self::Models(_) => Op::Models,
            Self::Provider(..) => Op::Provider,
            Self::Model(..) => Op::Model,
            Self::Env(..) => Op::Env,
            Self::Setup(_) => Op::Setup,
        }
    }

    fn request(&self, profile: &str, name: &str) -> Result<Request, Failure> {
        let mut query = vec![];
        if !profile.is_empty() {
            query.push(("profile", profile.to_owned()));
        }
        let mut path = TOOLSETS.to_owned();
        if !matches!(self, Self::List) {
            if !valid_name(name) {
                return Err(Failure::Failed);
            }
            path.push('/');
            path.push_str(&encode_path(name));
        }
        let (method, suffix, body) = match self {
            Self::List => (Method::GET, "", None),
            Self::Toggle(enabled) => (Method::PUT, "", Some(json!({"enabled": enabled}))),
            Self::Config => (Method::GET, "/config", None),
            Self::Models(provider) => {
                query.push(("provider", provider.clone()));
                (Method::GET, "/models", None)
            }
            Self::Provider(provider, capability) => {
                let mut body = json!({"provider": provider});
                if let Some(capability) = capability {
                    if name != "web" || !matches!(*capability, "search" | "extract") {
                        return Err(Failure::Failed);
                    }
                    body["capability"] = json!(capability);
                }
                (Method::PUT, "/provider", Some(body))
            }
            Self::Model(provider, model) => {
                (Method::PUT, "/model", Some(json!({"provider": provider, "model": model})))
            }
            Self::Env(key, value) => {
                if value.trim().is_empty() || value.contains(['\r', '\n', '\0']) {
                    return Err(Failure::Failed);
                }
                (Method::PUT, "/env", Some(json!({"env": {(key): value.trim()}})))
            }
            Self::Setup(key) => (Method::POST, "/post-setup", Some(json!({"key": key}))),
        };
        path.push_str(suffix);
        Ok(Request { method, path, query, body })
    }

    pub async fn run(
        self,
        gateway: Gateway,
        profile: String,
        name: String,
    ) -> Result<Reply, Failure> {
        let request = self.request(&profile, &name)?;
        let response = gateway
            .api_request_builder(request.method, &request.path, &request.query, request.body)
            .await?
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(|_| Failure::Failed)?;
        let value = Gateway::api_response(response).await?;
        if let Self::Setup(key) = self {
            if value["ok"] != true || value["key"] != key || value["name"] != SETUP_ACTION {
                return Err(Failure::Failed);
            }
            let pid = value["pid"].as_u64().ok_or(Failure::Unconfirmed)?;
            tokio::time::timeout(
                Duration::from_secs(300),
                wait_setup(&gateway, request.query, pid),
            )
            .await
            .map_err(|_| Failure::Unconfirmed)??;
            return Ok(Reply::Saved { needs_auth: false });
        }
        self.decode(&name, value)
    }

    fn decode(self, name: &str, value: Value) -> Result<Reply, Failure> {
        if matches!(self, Self::List) {
            return serde_json::from_value(value).map(Reply::List).map_err(|_| Failure::Failed);
        }
        if value["name"] != name {
            return Err(Failure::Failed);
        }
        match self {
            Self::Config => {
                serde_json::from_value(value).map(Reply::Config).map_err(|_| Failure::Failed)
            }
            Self::Models(provider) => {
                let catalog: Models = serde_json::from_value(value).map_err(|_| Failure::Failed)?;
                if !catalog.has_models || catalog.models.is_empty() {
                    return Ok(Reply::Models(None));
                }
                if catalog.provider.as_ref() != Some(&provider) {
                    return Err(Failure::Failed);
                }
                Ok(Reply::Models(Some(catalog)))
            }
            _ if value["ok"] != true => Err(Failure::Failed),
            Self::Toggle(enabled) if value["enabled"] == enabled => Ok(Reply::Toggled {
                enabled,
                setup_started: value["post_setup_started"].is_string(),
            }),
            Self::Provider(provider, capability)
                if value["provider"] == provider && value["capability"].as_str() == capability =>
            {
                Ok(Reply::Saved { needs_auth: value["needs_nous_auth"] == true })
            }
            Self::Model(_, model) if value["model"] == model => Ok(Reply::SelectedModel(model)),
            Self::Env(key, _)
                if value["saved"].as_array().is_some_and(|keys| keys.contains(&json!(key))) =>
            {
                Ok(Reply::Saved { needs_auth: false })
            }
            _ => Err(Failure::Failed),
        }
    }
}

// The gateway shares one action name across profiles and setup keys.
fn setup_finished(status: &Value, pid: u64) -> Result<bool, Failure> {
    if status["name"] != SETUP_ACTION || status["pid"] != pid {
        return Err(Failure::Unconfirmed);
    }
    match (status["running"].as_bool(), status["exit_code"].as_i64()) {
        (Some(true), _) => Ok(false),
        (Some(false), Some(0)) => Ok(true),
        (Some(false), Some(_)) => Err(Failure::Failed),
        _ => Err(Failure::Unconfirmed),
    }
}

async fn wait_setup(
    gateway: &Gateway,
    mut query: Vec<(&str, String)>,
    pid: u64,
) -> Result<(), Failure> {
    query.push(("lines", "1".into()));
    loop {
        let status = gateway
            .api(Method::GET, "api/actions/tools-post-setup/status", &query, None)
            .await
            .map_err(|_| Failure::Unconfirmed)?;
        if setup_finished(&status, pid)? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_toggles_are_profile_scoped_and_use_one_path_segment() {
        let request = Action::List.request("team", "").unwrap();
        assert_eq!(request.path, "api/tools/toolsets");
        assert_eq!(request.method, Method::GET);
        assert_eq!(request.query, [("profile", "team".into())]);
        let request = Action::Toggle(false).request("team", "a #b").unwrap();
        assert_eq!(request.path, "api/tools/toolsets/a%20%23b");
        assert_eq!(request.method, Method::PUT);
        assert_eq!(request.query, [("profile", "team".into())]);
        assert_eq!(request.body, Some(json!({"enabled":false})));
        for bad in ["", ".", "..", "bad/path"] {
            assert!(Action::Config.request("", bad).is_err());
        }
        let rows = json!([{"name":"stt","enabled":false,"configured":true,"tools":[]}]);
        let Reply::List(rows) = Action::List.decode("", rows).unwrap() else { panic!() };
        assert!(!rows[0].enabled);
        assert_eq!(rows[0].configured, Some(true));
        let reply = json!({"name":"stt","ok":true,"enabled":true,"post_setup_started":null});
        assert!(Action::Toggle(false).decode("stt", reply.clone()).is_err());
        assert!(Action::Toggle(true).decode("other", reply.clone()).is_err());
        assert!(matches!(
            Action::Toggle(true).decode("stt", reply),
            Ok(Reply::Toggled { enabled: true, setup_started: false })
        ));
    }

    #[test]
    fn web_capabilities_disambiguate_shared_backends() {
        let data = json!({
            "name":"web","has_category":true,
            "providers":[
                {"name":"Nous","managed_nous_feature":"web","web_backend":"firecrawl","capabilities":["search","extract"]},
                {"name":"Own","is_active":true,"web_backend":"firecrawl","capabilities":["search","extract"]},
                {"name":"Other","is_active":false,"web_backend":"firecrawl","capabilities":["search"]}
            ],
            "active_search_backend":"firecrawl","search_via_nous":true,
            "active_extract_backend":"firecrawl","extract_via_nous":false
        });
        let Reply::Config(config) = Action::Config.decode("web", data).unwrap() else { panic!() };
        let providers = &config.providers;
        assert!(config.active(&providers[0], Some("search")));
        assert!(!config.active(&providers[1], Some("search")));
        assert!(!config.active(&providers[0], Some("extract")));
        assert!(config.active(&providers[1], Some("extract")));
        assert!(!config.active(&providers[2], Some("extract")));
        assert_eq!(providers[2].web_choices().collect::<Vec<_>>(), ["search"]);
        let action = Action::Provider("Own".into(), Some("extract"));
        assert!(action.request("", "tts").is_err());
        let request = action.request("team", "web").unwrap();
        assert_eq!(request.path, "api/tools/toolsets/web/provider");
        assert_eq!(request.body, Some(json!({"provider":"Own","capability":"extract"})));
        let request = Action::Provider("Voice".into(), None).request("", "tts").unwrap();
        assert_eq!(request.body, Some(json!({"provider":"Voice"})));
        assert!(request.query.is_empty());
    }

    #[test]
    fn catalogs_are_optional_and_bound_to_the_requested_provider() {
        let action = || Action::Models("A & B".into());
        let request = action().request("team", "image_gen").unwrap();
        assert_eq!(request.path, "api/tools/toolsets/image_gen/models");
        assert_eq!(request.query, [("profile", "team".into()), ("provider", "A & B".into())]);
        let no_models = json!({"has_models":false,"models":[],"name":"tts"});
        assert!(matches!(action().decode("tts", no_models), Ok(Reply::Models(None))));
        let data = json!({"name":"image_gen","provider":"A & B","has_models":true,"models":[{"id":"org/one"}],"current":"org/one"});
        assert!(Action::Models("C".into()).decode("image_gen", data.clone()).is_err());
        let Reply::Models(Some(catalog)) = action().decode("image_gen", data).unwrap() else {
            panic!()
        };
        assert_eq!(catalog.current.as_deref(), Some("org/one"));
        let request =
            Action::Model("A & B".into(), "org/one".into()).request("team", "image_gen").unwrap();
        assert_eq!(request.method, Method::PUT);
        assert_eq!(request.path, "api/tools/toolsets/image_gen/model");
        assert_eq!(request.body, Some(json!({"provider":"A & B","model":"org/one"})));
    }

    #[test]
    fn only_the_edited_credential_is_sent_and_skipped_values_are_not_success() {
        let edit = |value: &str| Action::Env("KEY".into(), value.into());
        let request = edit(" new ").request("team", "web").unwrap();
        assert_eq!(request.path, "api/tools/toolsets/web/env");
        assert_eq!(request.body, Some(json!({"env":{"KEY":"new"}})));
        assert!(edit(" ").request("", "web").is_err());
        assert!(edit("bad\nOTHER=1").request("", "web").is_err());
        let skipped =
            json!({"ok":true,"name":"web","skipped":["KEY"],"saved":[],"is_set":{"KEY":true}});
        assert!(edit("new").decode("web", skipped).is_err());
        assert!(edit("new").decode("web", json!({"ok":true,"name":"web","saved":["KEY"]})).is_ok());
    }

    #[test]
    fn setup_skips_interactive_hooks_and_only_accepts_our_process_exit() {
        let provider = |key: &str| {
            serde_json::from_value::<Provider>(json!({"name":"test","post_setup":key})).unwrap()
        };
        assert_eq!(provider("openai_codex").setup_key(), None);
        assert_eq!(provider("xai_grok").setup_key(), None);
        assert_eq!(provider("chromium").setup_key(), Some("chromium"));
        let request = Action::Setup("chromium".into()).request("work", "browser").unwrap();
        assert_eq!(request.method, Method::POST);
        assert_eq!(request.path, "api/tools/toolsets/browser/post-setup");
        assert_eq!(request.body, Some(json!({"key":"chromium"})));
        let mut event = json!({"name":"tools-post-setup","running":true,"pid":12,"exit_code":null});
        assert_eq!(setup_finished(&event, 12), Ok(false));
        event["running"] = json!(false);
        assert_eq!(setup_finished(&event, 12), Err(Failure::Unconfirmed));
        event["exit_code"] = json!(1);
        assert_eq!(setup_finished(&event, 12), Err(Failure::Failed));
        event["exit_code"] = json!(0);
        assert_eq!(setup_finished(&event, 99), Err(Failure::Unconfirmed));
        assert_eq!(setup_finished(&event, 12), Ok(true));
    }
}
