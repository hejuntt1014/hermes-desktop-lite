use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::{
    encode_path,
    gateway::{Gateway, is_not_found, missing_rest_method},
    i18n::text as tr,
};

const ACCOUNTS: &str = "api/providers/oauth";
const KEYS: &str = "api/env";
const ENDPOINTS: &str = "api/providers/custom-endpoints";

// Deliberately omit token/key previews, raw values and untrusted error text.
#[derive(Deserialize)]
pub(super) struct Account {
    pub id: String,
    pub name: String,
    pub flow: String,
    pub cli_command: Option<String>,
    pub disconnectable: Option<bool>,
    pub status: Status,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Status {
    pub logged_in: bool,
    pub inherited: bool,
    pub source: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Key {
    pub is_set: bool,
    pub provider_label: Option<String>,
    #[serde(default)]
    pub channel_managed: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct Endpoint {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_mode: Option<String>,
    pub source: Option<String>,
    #[serde(default)]
    pub has_api_key: bool,
    #[serde(default)]
    pub is_current: bool,
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Missing,
    Failed,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        if missing_rest_method(&error) { Self::Missing } else { Self::Failed }
    }
}

pub(super) struct Catalog {
    pub accounts: Result<Vec<Account>, Failure>,
    pub keys: Result<BTreeMap<String, Key>, Failure>,
    pub endpoints: Result<Vec<Endpoint>, Failure>,
}

#[derive(Clone)]
pub(super) struct Scope {
    pub gateway: Gateway,
    pub profile: String,
}

impl Scope {
    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        let query = (!self.profile.is_empty()).then(|| ("profile", self.profile.clone()));
        let response = self
            .gateway
            .api_request_builder(method, path, query.as_slice(), body)
            .await?
            // Endpoint validation can make three sequential eight-second probes.
            .timeout(Duration::from_secs(45))
            .send()
            .await?;
        Gateway::api_response(response).await
    }

    pub async fn catalog(&self) -> Catalog {
        let (accounts, keys, endpoints) = tokio::join!(
            self.send(Method::GET, ACCOUNTS, None),
            self.send(Method::GET, KEYS, None),
            self.send(Method::GET, ENDPOINTS, None)
        );
        Catalog {
            accounts: accounts
                .map_err(Failure::from)
                .and_then(|mut v| decode(v.get_mut("providers").ok_or(Failure::Failed)?.take())),
            keys: keys.map_err(Failure::from).and_then(decode),
            endpoints: endpoints
                .map_err(Failure::from)
                .and_then(|mut v| decode(v.get_mut("endpoints").ok_or(Failure::Failed)?.take())),
        }
    }

    pub async fn perform(
        &self,
        action: Action,
        id: &str,
        session: &str,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let (method, path) = action.route(id, session)?;
        let result = match self.send(method, &path, body).await {
            Err(error)
                if matches!(action, Action::Poll | Action::Submit)
                    && !missing_rest_method(&error)
                    && is_not_found(&error) =>
            {
                return Ok(Reply::Expired);
            }
            response => response?,
        };
        match action {
            Action::Start => Ok(Reply::Login(Login::new(self.clone(), id, result)?)),
            Action::Submit | Action::Poll => Ok(match result["status"].as_str() {
                Some("pending") => Reply::Pending,
                Some("approved") => Reply::Done,
                Some("expired") => Reply::Expired,
                _ => Reply::Denied,
            }),
            Action::CheckKey | Action::CheckEndpoint => Ok(Reply::Probe(decode(result)?)),
            _ if result["ok"] == true => Ok(Reply::Done),
            _ => Err(Failure::Failed),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Failure> {
    serde_json::from_value(value).map_err(|_| Failure::Failed)
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Action {
    Start,
    Poll,
    Submit,
    Disconnect,
    CheckKey,
    SaveKey,
    RemoveKey,
    CheckEndpoint,
    SaveEndpoint,
    Activate,
    RemoveEndpoint,
}

fn segment(id: &str) -> Result<String, Failure> {
    if matches!(id.trim(), "" | "." | "..") { Err(Failure::Failed) } else { Ok(encode_path(id)) }
}

impl Action {
    fn route(self, id: &str, session: &str) -> Result<(Method, String), Failure> {
        Ok(match self {
            Self::Start => (Method::POST, format!("{ACCOUNTS}/{}/start", segment(id)?)),
            Self::Poll => (Method::GET, format!("{ACCOUNTS}/{}/poll/{}", segment(id)?, segment(session)?)),
            Self::Submit => (Method::POST, format!("{ACCOUNTS}/{}/submit", segment(id)?)),
            Self::Disconnect => (Method::DELETE, format!("{ACCOUNTS}/{}", segment(id)?)),
            Self::CheckKey => (Method::POST, "api/providers/validate".into()),
            Self::SaveKey => (Method::PUT, KEYS.into()),
            Self::RemoveKey => (Method::DELETE, KEYS.into()),
            Self::CheckEndpoint => (Method::POST, format!("{ENDPOINTS}/validate")),
            Self::SaveEndpoint => (Method::POST, ENDPOINTS.into()),
            Self::Activate => (Method::POST, format!("{ENDPOINTS}/{}/activate", segment(id)?)),
            Self::RemoveEndpoint => (Method::DELETE, format!("{ENDPOINTS}/{}", segment(id)?)),
        })
    }
}

pub(super) enum Reply {
    Login(Login),
    Pending,
    Expired,
    Denied,
    Done,
    Probe(Probe),
}

#[derive(Deserialize, serde::Serialize)]
struct ModelDetail {
    id: String,
    canonical_model: Option<String>,
    reasoning_effort: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Probe {
    pub ok: bool,
    pub reachable: bool,
    pub resolved_base_url: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    model_details: Vec<ModelDetail>,
}

impl Probe {
    pub fn message(&self) -> &'static str {
        match (self.ok, self.reachable) {
            (true, true) => tr("验证通过"),
            (true, false) => tr("网关无法验证此项，可以直接保存"),
            (false, false) => tr("无法连接提供商，请检查网络或地址"),
            (false, true) => tr("验证失败，请检查密钥或接口配置"),
        }
    }
}

fn http_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub(super) fn base_url(raw: &str) -> Option<Url> {
    http_url(raw).filter(|u| u.query().is_none() && u.fragment().is_none())
}

pub(super) struct Login {
    pub provider: String,
    pub session: String,
    pub url: Url,
    pub code: Option<String>,
    pub pkce: bool,
    pub interval: Duration,
    pub expires: Instant,
    cancel: Option<(Scope, tokio::runtime::Handle)>,
}

impl Login {
    fn new(scope: Scope, provider: &str, value: Value) -> Result<Self, Failure> {
        let raw = |key: &str| value[key].as_str().unwrap_or("").trim();
        let session = raw("session_id");
        segment(session)?;
        let pkce = match raw("flow") {
            "pkce" => true,
            "device_code" => false,
            _ => return Err(Failure::Failed),
        };
        let url = http_url(raw(if pkce { "auth_url" } else { "verification_url" })).ok_or(Failure::Failed)?;
        let code = raw("user_code");
        Ok(Self {
            provider: provider.into(),
            session: session.into(),
            url,
            pkce,
            code: (!pkce && !code.is_empty()).then(|| code.to_owned()),
            interval: Duration::from_secs(value["poll_interval"].as_u64().unwrap_or(3).clamp(1, 60)),
            expires: Instant::now()
                + Duration::from_secs(value["expires_in"].as_u64().unwrap_or(900).min(3600)),
            cancel: Some((scope, tokio::runtime::Handle::current())),
        })
    }

    pub fn settled(&mut self) {
        self.cancel = None;
    }
}

// Also covers a closed settings window, a profile change, and a /start
// response that arrives after the UI has already abandoned the request.
impl Drop for Login {
    fn drop(&mut self) {
        if let Some((scope, runtime)) = self.cancel.take() {
            let path = format!("{ACCOUNTS}/sessions/{}", encode_path(&self.session));
            runtime.spawn(async move {
                let _ = scope.send(Method::DELETE, &path, None).await;
            });
        }
    }
}

pub(super) fn endpoint_body(
    name: &str,
    url: &str,
    model: &str,
    key: &str,
    saved: Option<&Endpoint>,
    probe: Option<&Probe>,
    save: bool,
) -> Result<Value, &'static str> {
    let base = base_url(url).ok_or(tr("请输入不含凭据和查询参数的 HTTP 或 HTTPS 地址"))?;
    let mut body = json!({"name":name, "base_url":url, "model":model});
    if !key.is_empty() {
        body["api_key"] = json!(key);
    }
    if let Some(endpoint) = saved {
        if endpoint.has_api_key && key.is_empty() {
            return Err(tr("请重新输入密钥以验证接口"));
        }
        body["api_mode"] = json!(endpoint.api_mode);
    }
    if save {
        if name.is_empty() {
            return Err(tr("请输入接口名称"));
        }
        if let Some(probe) = probe.filter(|p| p.ok) {
            // A successful probe may have added or removed /v1. Never move a key to a different origin.
            if let Some(resolved) = probe.resolved_base_url.as_deref().and_then(base_url)
                && resolved.origin() == base.origin()
            {
                body["base_url"] = json!(resolved.as_str());
            }
            if model.is_empty()
                && let Some(first) = probe.models.first()
            {
                body["model"] = json!(first);
            }
            body["models"] = json!(probe.models);
            if !probe.model_details.is_empty() {
                body["model_details"] = json!(probe.model_details);
            }
        }
        if body["model"] == "" {
            return Err(tr("请输入默认模型"));
        }
    }
    Ok(body)
}

pub(super) fn key_body(key: &str, value: &str) -> Result<Value, &'static str> {
    if key.is_empty()
        || key.starts_with(|c: char| c.is_ascii_digit())
        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(tr("请输入有效的环境变量名"));
    }
    if value.is_empty() {
        return Err(tr("请输入新值"));
    }
    Ok(json!({"key":key, "value":value}))
}

// POST is an upsert. Check both literal and normalized names before adding.
pub(super) fn endpoint_exists(rows: &[Endpoint], name: &str) -> bool {
    let slug = name
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = slug.trim_matches(['-', '_']);
    let slug = if slug.is_empty() { "custom" } else { slug };
    rows.iter().any(|e| {
        e.id.eq_ignore_ascii_case(name)
            || e.id.eq_ignore_ascii_case(slug)
            || e.name.eq_ignore_ascii_case(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_encode_each_identifier_and_keep_env_keys_in_the_body() {
        assert_eq!(
            Action::Poll.route("p/q", "a b").unwrap(),
            (Method::GET, "api/providers/oauth/p%2Fq/poll/a%20b".into())
        );
        assert_eq!(
            Action::Activate.route("Local.1:2", "").unwrap(),
            (Method::POST, "api/providers/custom-endpoints/Local.1%3A2/activate".into())
        );
        assert!(Action::RemoveEndpoint.route("..", "").is_err());
        assert_eq!(Action::RemoveKey.route("FOO", "").unwrap(), (Method::DELETE, KEYS.into()));
        assert_eq!(key_body("FOO", "new").unwrap(), json!({"key":"FOO","value":"new"}));
        assert!(key_body("FOO", "").is_err());
        assert!(key_body("BAD=KEY", "new").is_err());
    }

    #[tokio::test]
    async fn sign_in_uses_the_flow_specific_link_and_code() {
        let scope = Scope {
            gateway: Gateway::new("https://example.org", crate::settings::RemoteAuth::Token, String::new())
                .unwrap(),
            profile: "work".to_owned(),
        };
        let mut device = Login::new(
            scope.clone(),
            "provider",
            json!({
                "session_id":"a", "flow":"device_code", "user_code":"ABCD",
                "verification_url":"https://example.org/device", "poll_interval":5
            }),
        )
        .unwrap();
        device.settled();
        assert_eq!(device.code.as_deref(), Some("ABCD"));
        assert_eq!(device.interval, Duration::from_secs(5));
        let mut browser = Login::new(
            scope,
            "provider",
            json!({
                "session_id":"b", "flow":"pkce", "auth_url":"https://example.org/login?state=a"
            }),
        )
        .unwrap();
        browser.settled();
        assert!(browser.pkce && browser.code.is_none());
        assert_eq!(browser.url.query(), Some("state=a"));
        assert!(http_url("file:///tmp/example").is_none());
    }

    #[test]
    fn credentials_and_endpoint_previews_are_not_inputs() {
        let account: Account = decode(json!({
            "id":"sdk", "flow":"external", "name":"SDK", "disconnectable":false,
            "status":{"logged_in":true,"token_preview":"partial"}
        }))
        .unwrap();
        assert!(account.status.logged_in);
        assert_eq!(account.disconnectable, Some(false));
        let key: Key = decode(json!({"is_set":true,"redacted_value":"partial"})).unwrap();
        assert!(key.is_set);
        let endpoint: Endpoint = decode(json!({
            "id":"my-host", "name":"My host", "model":"model", "base_url":"https://example.org",
            "has_api_key":true, "api_key_preview":"partial"
        }))
        .unwrap();
        assert!(
            endpoint_body("test", &endpoint.base_url, "model", "", Some(&endpoint), None, false).is_err()
        );
        let rows = [endpoint];
        assert!(endpoint_exists(&rows, "My.Host"));
        assert!(!endpoint_exists(&rows, "another"));
    }

    #[test]
    fn successful_probe_preserves_discovery_and_only_normalizes_the_same_origin() {
        let mut probe: Probe = decode(json!({
            "ok":true, "reachable":true, "resolved_base_url":"https://example.org/v1",
            "models":["one","two"],
            "model_details":[{"id":"two","canonical_model":"one","reasoning_effort":"high"}]
        }))
        .unwrap();
        let save = |probe: &Probe| {
            endpoint_body("test", "https://example.org", "", "", None, Some(probe), true).unwrap()
        };
        let body = save(&probe);
        assert_eq!(body["base_url"], "https://example.org/v1");
        assert_eq!(body["model"], "one");
        assert_eq!(body["models"], json!(["one", "two"]));
        assert_eq!(body["model_details"][0]["canonical_model"], "one");
        assert!(body.get("api_key").is_none());
        probe.resolved_base_url = Some("https://other.example.org/v1".into());
        assert_eq!(save(&probe)["base_url"], "https://example.org");
        assert!(base_url("https://user:pass@example.org").is_none());
        assert!(base_url("https://example.org/?key=value").is_none());
    }

    #[test]
    fn skipped_probe_does_not_claim_the_key_is_valid() {
        let probe: Probe = decode(json!({"ok":true,"reachable":false})).unwrap();
        assert_ne!(probe.message(), tr("验证通过"));
    }
}
