use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::{
    encode_path,
    gateway::{Gateway, missing_rest_method},
};

const BASE: &str = "api/messaging";

#[derive(Deserialize)]
pub(super) struct Catalog {
    pub platforms: Vec<Platform>,
    #[serde(default)]
    pub available: Vec<Plugin>,
}

#[derive(Deserialize)]
pub(super) struct Plugin {
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub disclosure: String,
    #[serde(default)]
    pub blocked: String,
    #[serde(default)]
    pub blocked_reason: String,
}

#[derive(Deserialize)]
pub(super) struct Platform {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub docs_url: Option<String>,
    pub enabled: bool,
    pub configured: bool,
    pub state: Option<String>,
    #[serde(default)]
    pub relay_exclusive: bool,
    #[serde(default)]
    pub disabled_by_relay: bool,
    pub whatsapp_setup: Option<WhatsAppSetup>,
    #[serde(default)]
    pub env_vars: Vec<Field>,
}

#[derive(Deserialize)]
pub(super) struct WhatsAppSetup {
    pub mode: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Field {
    pub key: String,
    pub prompt: Option<String>,
    pub description: Option<String>,
    pub help: Option<String>,
    pub url: Option<String>,
    pub required: bool,
    pub is_set: bool,
    pub is_password: bool,
    #[serde(default)]
    pub is_list: bool,
    #[serde(default)]
    pub advanced: bool,
    value: Option<String>,
}

impl Field {
    // Only allowlists have editable existing values. Ignore credential previews.
    pub fn initial(&self) -> &str {
        if self.is_list && !self.is_password { self.value.as_deref().unwrap_or("") } else { "" }
    }
}

impl Platform {
    pub fn editable(&self) -> bool {
        !self.relay_exclusive && !self.disabled_by_relay && segment(&self.id).is_ok()
    }

    pub fn guide(&self) -> Option<Guide> {
        match self.id.as_str() {
            "telegram" => Some(Guide::Telegram),
            "whatsapp" => Some(Guide::WhatsApp),
            _ => None,
        }
    }

    pub fn changes(&self, enabled: bool, edits: Vec<(String, bool)>) -> Result<Value, Failure> {
        if !self.editable() || edits.len() != self.env_vars.len() {
            return Err(Failure::Failed);
        }
        let mut env = serde_json::Map::new();
        let mut clear = Vec::new();
        for (field, (value, remove)) in self.env_vars.iter().zip(edits) {
            let value = value.trim();
            if field.is_set && (remove || value.is_empty() && !field.initial().is_empty()) {
                clear.push(&field.key);
            } else if !value.is_empty() && value != field.initial().trim() {
                if value.contains(['\0', '\n', '\r']) {
                    return Err(Failure::Failed);
                }
                env.insert(field.key.clone(), json!(value));
            }
        }
        let mut body = json!({"env":env,"clear_env":clear});
        if enabled != self.enabled {
            body["enabled"] = json!(enabled);
        } else if env.is_empty() && clear.is_empty() {
            return Err(Failure::Unchanged);
        }
        Ok(body)
    }
}

pub(super) fn web_link(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn segment(id: &str) -> Result<String, Failure> {
    if matches!(id.trim(), "" | "." | "..")
        || id.contains(['/', '\\'])
        || id.chars().any(char::is_control)
    {
        return Err(Failure::Failed);
    }
    Ok(encode_path(id))
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Guide {
    Telegram,
    WhatsApp,
}

impl Guide {
    fn id(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::WhatsApp => "whatsapp",
        }
    }

    pub fn start(self, bot_name: &str, self_chat: bool) -> Action {
        let body = match self {
            Self::Telegram if bot_name.trim().is_empty() => json!({}),
            Self::Telegram => json!({"bot_name":bot_name.trim()}),
            Self::WhatsApp => json!({"mode":if self_chat { "self-chat" } else { "bot" }}),
        };
        Action::Start(self, body)
    }

    pub fn apply(self, id: &str, users: &str) -> Result<Action, Failure> {
        let ids: Vec<_> =
            users.split([',', '，']).map(str::trim).filter(|s| !s.is_empty()).collect();
        let body = match self {
            Self::Telegram => {
                if ids.is_empty() || ids.iter().any(|s| !s.bytes().all(|b| b.is_ascii_digit())) {
                    return Err(Failure::InvalidUsers);
                }
                json!({"allowed_user_ids":ids})
            }
            // The gateway retains the mode from start. Blank keeps its allowlist
            // (or defaults to the linked account in self-chat mode).
            Self::WhatsApp => json!({"allowed_users":ids.join(",")}),
        };
        Ok(Action::Apply(self, id.into(), body))
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Op {
    List,
    Save,
    Test,
    Install,
    Start(Guide),
    Poll(Guide),
    Apply(Guide),
}

pub(super) enum Action {
    List,
    Save(String, Value),
    Test(String),
    Install(String),
    Start(Guide, Value),
    Poll(Guide, String),
    Apply(Guide, String, Value),
}

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Missing,
    Expired,
    Failed,
    Retry,
    Unchanged,
    InvalidUsers,
    Refused(String),
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        if missing_rest_method(&error) { Self::Missing } else { Self::Failed }
    }
}

pub(super) enum Reply {
    List(Catalog),
    Test(Connection, String),
    Installed(Vec<String>),
    Saved { restart: bool, incomplete: bool },
    Started(Session, Status),
    Progress(Status),
}

#[derive(Debug, PartialEq)]
pub(super) enum Connection {
    Failed,
    Connected,
    Open,
    NoUsers,
}

#[derive(Debug, PartialEq)]
pub(super) enum Status {
    Waiting { qr: Option<String>, link: Option<String> },
    Ready { account: String, owner: String },
}

fn progress(guide: Guide, id: &str, starting: bool, data: &Value) -> Result<Status, Failure> {
    let text = |k: &str| data[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    if guide == Guide::WhatsApp && text("pairing_id") != Some(id) {
        return Err(Failure::Failed);
    }
    let status =
        if starting && guide == Guide::Telegram { "waiting" } else { text("status").unwrap_or("") };
    match (guide, status) {
        (Guide::Telegram, "ready") => Ok(Status::Ready {
            account: text("bot_username").unwrap_or("").into(),
            owner: text("owner_user_id")
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .unwrap_or("")
                .into(),
        }),
        (Guide::WhatsApp, "connected") => Ok(Status::Ready {
            account: text("account_name")
                .or_else(|| text("account_phone"))
                .or_else(|| text("account_id"))
                .unwrap_or("")
                .into(),
            owner: String::new(),
        }),
        (_, "expired" | "claimed" | "cancelled") => Err(Failure::Expired),
        (_, "waiting") | (Guide::WhatsApp, "starting") => {
            let link =
                if guide == Guide::Telegram { text("deep_link").and_then(web_link) } else { None };
            let qr = text("qr_payload").map(str::to_owned).or_else(|| link.clone());
            if starting && guide == Guide::Telegram && qr.is_none() {
                return Err(Failure::Failed);
            }
            Ok(Status::Waiting { qr, link })
        }
        _ => Err(Failure::Failed),
    }
}

#[derive(Clone)]
pub(super) struct Scope {
    pub gateway: Gateway,
    pub profile: String,
}

impl Scope {
    fn query(&self) -> Vec<(&'static str, String)> {
        if self.profile.is_empty() { vec![] } else { vec![("profile", self.profile.clone())] }
    }
}

pub(super) struct Session {
    pub id: String,
    cancel: Option<(Scope, String, tokio::runtime::Handle)>,
}

impl Session {
    pub fn settled(&mut self) {
        self.cancel = None;
    }
}

// Release the WhatsApp bridge reservation even if the window closes or the
// profile changes before the start response reaches the settings panel.
impl Drop for Session {
    fn drop(&mut self) {
        if let Some((scope, path, runtime)) = self.cancel.take() {
            runtime.spawn(async move {
                let _ = scope.gateway.api(Method::DELETE, &path, &scope.query(), None).await;
            });
        }
    }
}

fn pairing_path(guide: Guide, id: &str) -> Result<String, Failure> {
    Ok(format!("{BASE}/{}/onboarding/{}", guide.id(), segment(id)?))
}

impl Action {
    pub fn op(&self) -> Op {
        match self {
            Self::List => Op::List,
            Self::Save(..) => Op::Save,
            Self::Test(_) => Op::Test,
            Self::Install(_) => Op::Install,
            Self::Start(g, _) => Op::Start(*g),
            Self::Poll(g, _) => Op::Poll(*g),
            Self::Apply(g, ..) => Op::Apply(*g),
        }
    }

    fn request(&self) -> Result<(Method, String, Option<Value>), Failure> {
        Ok(match self {
            Self::List => (Method::GET, format!("{BASE}/platforms"), None),
            Self::Save(id, body) => {
                (Method::PUT, format!("{BASE}/platforms/{}", segment(id)?), Some(body.clone()))
            }
            Self::Test(id) => {
                (Method::POST, format!("{BASE}/platforms/{}/test", segment(id)?), None)
            }
            Self::Install(name) => (
                Method::POST,
                format!("{BASE}/catalog/{}/install", segment(name)?),
                Some(json!({})),
            ),
            Self::Start(g, body) => (Method::POST, pairing_path(*g, "start")?, Some(body.clone())),
            Self::Poll(g, id) => (Method::GET, pairing_path(*g, id)?, None),
            Self::Apply(g, id, body) => {
                (Method::POST, format!("{}/apply", pairing_path(*g, id)?), Some(body.clone()))
            }
        })
    }

    pub async fn run(self, scope: Scope) -> Result<Reply, Failure> {
        let (method, path, body) = self.request()?;
        let response = scope
            .gateway
            .api_request_builder(method, &path, &scope.query(), body)
            .await?
            .timeout(Duration::from_secs(if matches!(self, Self::Install(_)) { 300 } else { 30 }))
            .send()
            .await
            .map_err(|_| Failure::Retry)?;
        let status = response.status();
        let data = Gateway::api_response(response).await.map_err(|e| {
            if missing_rest_method(&e) {
                Failure::Missing
            } else if matches!(self, Self::Poll(..) | Self::Apply(..))
                && matches!(status, StatusCode::GONE | StatusCode::NOT_FOUND)
            {
                Failure::Expired
            } else if status.is_server_error() {
                Failure::Retry
            } else {
                Failure::Failed
            }
        })?;
        if let Self::Start(g, _) = self {
            let id = data["pairing_id"].as_str().ok_or(Failure::Failed)?;
            let path = pairing_path(g, id)?;
            let session = Session {
                id: id.to_owned(),
                cancel: Some((scope, path, tokio::runtime::Handle::current())),
            };
            return Ok(Reply::Started(session, progress(g, id, true, &data)?));
        }
        self.decode(data)
    }

    fn decode(self, data: Value) -> Result<Reply, Failure> {
        match self {
            Self::List => {
                serde_json::from_value(data).map(Reply::List).map_err(|_| Failure::Failed)
            }
            Self::Test(_) => {
                // A successful connection can still reject every sender.
                let connection = match (data["ok"].as_bool(), data["auth_posture"].as_str()) {
                    (Some(false), _) => Connection::Failed,
                    (Some(true), Some("deny_all")) => Connection::NoUsers,
                    (Some(true), Some("open")) => Connection::Open,
                    (Some(true), _) => Connection::Connected,
                    (None, _) => return Err(Failure::Failed),
                };
                Ok(Reply::Test(connection, data["message"].as_str().unwrap_or("").to_owned()))
            }
            Self::Poll(g, id) => progress(g, &id, false, &data).map(Reply::Progress),
            Self::Install(_) if data["ok"] == false => {
                Err(Failure::Refused(data["error"].as_str().unwrap_or("").to_owned()))
            }
            _ if data["ok"] != true => Err(Failure::Failed),
            Self::Save(id, _) if data["platform"] == id => Ok(Reply::Saved {
                restart: !data["live"]["applied"].as_bool().unwrap_or(data["hot_served"] == true),
                incomplete: data["live"]["state"] == "not_configured",
            }),
            Self::Apply(g, ..) if data["platform"] == g.id() => {
                Ok(Reply::Saved { restart: data["needs_restart"] != false, incomplete: false })
            }
            Self::Install(_) => Ok(Reply::Installed(
                data["warnings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
            )),
            _ => Err(Failure::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbitrary_platform_fields_preserve_credentials_and_send_only_changes() {
        let Reply::List(catalog) = Action::List.decode(json!({"platforms":[{
            "id":"new adapter", "name":"New", "enabled":false, "configured":true,
            "env_vars":[
                {"key":"TOKEN","is_password":true,"is_set":true,"required":true,
                 "value":"ignored","redacted_value":"preview","prompt":"Bot token"},
                {"key":"ALLOWED_USERS","is_password":false,"is_set":true,
                 "is_list":true,"value":"123,456","required":false},
                {"key":"PORT","is_password":false,"is_set":false,"required":false,"advanced":true}
            ]
        }]})).unwrap() else {panic!()};
        assert!(catalog.available.is_empty());
        let platform = &catalog.platforms[0];
        assert_eq!(platform.env_vars[0].initial(), "");
        assert_eq!(platform.env_vars[1].initial(), "123,456");
        let edits = |clear, users: &str, port: &str| {
            vec![(String::new(), clear), (users.into(), false), (port.into(), false)]
        };
        assert_eq!(platform.changes(false, edits(false, "123,456", "")), Err(Failure::Unchanged));
        let body = platform.changes(true, edits(false, "123,456", " 8000 ")).unwrap();
        assert_eq!(body, json!({"enabled":true,"env":{"PORT":"8000"},"clear_env":[]}));
        assert_eq!(
            Action::Save(platform.id.clone(), body.clone()).request().unwrap(),
            (Method::PUT, "api/messaging/platforms/new%20adapter".into(), Some(body))
        );
        assert_eq!(
            platform.changes(false, edits(true, "", "")).unwrap(),
            json!({"env":{},"clear_env":["TOKEN","ALLOWED_USERS"]})
        );
        assert!(platform.changes(true, edits(false, "123", "123\nBAD=value")).is_err());
    }

    #[test]
    fn scope_and_routes_do_not_leak_identifiers_across_segments() {
        let mut scope = Scope {
            gateway: Gateway::new(
                "https://example.org",
                crate::settings::RemoteAuth::Token,
                String::new(),
            )
            .unwrap(),
            profile: "work".into(),
        };
        assert_eq!(scope.query(), [("profile", "work".to_owned())]);
        scope.profile.clear();
        assert!(scope.query().is_empty());
        assert_eq!(
            Action::List.request().unwrap(),
            (Method::GET, "api/messaging/platforms".into(), None)
        );
        assert_eq!(
            Action::Test("x#y".into()).request().unwrap(),
            (Method::POST, "api/messaging/platforms/x%23y/test".into(), None)
        );
        assert_eq!(
            Action::Install("x y".into()).request().unwrap(),
            (Method::POST, "api/messaging/catalog/x%20y/install".into(), Some(json!({})))
        );
        for invalid in ["", "..", "/path", "a/b"] {
            assert!(Action::Install(invalid.into()).request().is_err());
            assert!(Action::Poll(Guide::WhatsApp, invalid.into()).request().is_err());
        }
    }

    #[test]
    fn test_and_install_failures_are_not_successful_saves() {
        assert!(
            matches!(Action::Test("x".into()).decode(json!({"ok":false,"message":"disabled"})),
            Ok(Reply::Test(Connection::Failed,detail)) if detail=="disabled")
        );
        assert!(matches!(
            Action::Test("x".into()).decode(json!({"ok":true,"auth_posture":"deny_all"})),
            Ok(Reply::Test(Connection::NoUsers, _))
        ));
        assert!(matches!(
            Action::Install("x".into()).decode(json!({"ok":false,"error":"blocked"})),
            Err(Failure::Refused(reason)) if reason == "blocked"
        ));
        let save = |response| Action::Save("x".into(), json!({})).decode(response);
        assert!(matches!(
            save(json!({"ok":true,"platform":"x","hot_served":true})),
            Ok(Reply::Saved { restart: false, .. })
        ));
        assert!(matches!(
            save(json!({"ok":true,"platform":"x","hot_served":true,"live":{"applied":false}})),
            Ok(Reply::Saved { restart: true, .. })
        ));
        assert!(matches!(
            save(json!({"ok":true,"platform":"x"})),
            Ok(Reply::Saved { restart: true, .. })
        ));
        assert!(save(json!({"ok":true,"platform":"other"})).is_err());
    }

    #[test]
    fn telegram_uses_the_start_link_and_requires_numeric_users_before_apply() {
        let guide = Guide::Telegram;
        assert_eq!(
            guide.start(" Example ", false).request().unwrap(),
            (
                Method::POST,
                "api/messaging/telegram/onboarding/start".into(),
                Some(json!({"bot_name":"Example"}))
            )
        );
        let link = "https://t.me/example?start=123";
        assert_eq!(
            progress(guide, "p", true, &json!({"deep_link":link})),
            Ok(Status::Waiting { qr: Some(link.into()), link: Some(link.into()) })
        );
        assert!(progress(guide, "p", true, &json!({"deep_link":"file:///tmp/setup"})).is_err());
        assert_eq!(
            progress(guide, "p", false, &json!({"status":"waiting"})),
            Ok(Status::Waiting { qr: None, link: None })
        );
        assert_eq!(
            progress(
                guide,
                "p",
                false,
                &json!({"status":"ready","owner_user_id":"123","bot_username":"bot"})
            ),
            Ok(Status::Ready { account: "bot".into(), owner: "123".into() })
        );
        for users in ["", " , ", "123,bad"] {
            assert!(matches!(guide.apply("p", users), Err(Failure::InvalidUsers)));
        }
        assert_eq!(
            guide.apply("p", "123， 456").unwrap().request().unwrap(),
            (
                Method::POST,
                "api/messaging/telegram/onboarding/p/apply".into(),
                Some(json!({"allowed_user_ids":["123","456"]}))
            )
        );
    }

    #[test]
    fn whatsapp_accepts_an_existing_link_or_a_rotating_qr() {
        let guide = Guide::WhatsApp;
        assert_eq!(
            guide.start("", true).request().unwrap(),
            (
                Method::POST,
                "api/messaging/whatsapp/onboarding/start".into(),
                Some(json!({"mode":"self-chat"}))
            )
        );
        assert_eq!(
            Action::Poll(guide, "a b".into()).request().unwrap(),
            (Method::GET, "api/messaging/whatsapp/onboarding/a%20b".into(), None)
        );
        for qr in ["first", "second"] {
            let value = json!({"pairing_id":"p","status":"waiting","qr_payload":qr});
            assert_eq!(
                progress(guide, "p", false, &value),
                Ok(Status::Waiting { qr: Some(qr.into()), link: None })
            );
            assert!(progress(guide, "other", false, &value).is_err());
        }
        let value = json!({"pairing_id":"p","status":"connected","account_name":"Example","qr_payload":"stale"});
        assert_eq!(
            progress(guide, "p", true, &value),
            Ok(Status::Ready { account: "Example".into(), owner: "".into() })
        );
        assert_eq!(
            progress(guide, "p", false, &json!({"pairing_id":"p","status":"expired"})),
            Err(Failure::Expired)
        );
        assert_eq!(
            guide.apply("p", "+123, +456").unwrap().request().unwrap(),
            (
                Method::POST,
                "api/messaging/whatsapp/onboarding/p/apply".into(),
                Some(json!({"allowed_users":"+123,+456"}))
            )
        );
    }
}
