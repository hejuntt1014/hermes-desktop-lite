use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::gateway::{Gateway, missing_rest_method};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Installed,
    Official,
    Search,
    Content,
    Preview,
    Toggle(bool),
    Updates,
    Install,
    Uninstall,
    Update,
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

#[derive(Deserialize)]
pub(super) struct Entry {
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub enabled: Option<bool>,
    pub provenance: Option<String>,
    pub source: Option<String>,
    pub trust_level: Option<String>,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(skip)]
    pub installed_name: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Document {
    #[serde(alias = "skill_md")]
    pub content: String,
    #[serde(default)]
    pub files: Vec<String>,
}

pub(super) enum Reply {
    List(Vec<Entry>, bool),
    Document(Document),
    Updates(Vec<String>),
    Toggled,
    Completed,
}

struct Request {
    method: Method,
    path: &'static str,
    query: Vec<(&'static str, String)>,
    body: Option<Value>,
}

impl Action {
    pub fn path(self) -> &'static str {
        match self {
            Self::Installed => "api/skills",
            Self::Content => "api/skills/content",
            Self::Toggle(_) => "api/skills/toggle",
            Self::Official => "api/skills/hub/official",
            Self::Search => "api/skills/hub/search",
            Self::Preview => "api/skills/hub/preview",
            Self::Updates => "api/skills/hub/updates",
            Self::Install => "api/skills/hub/install",
            Self::Uninstall => "api/skills/hub/uninstall",
            Self::Update => "api/skills/hub/update",
        }
    }

    pub fn writes(self) -> bool {
        matches!(self, Self::Toggle(_) | Self::Install | Self::Uninstall | Self::Update)
    }

    fn request(self, profile: &str, key: &str) -> Request {
        let mut query = Vec::new();
        if !profile.is_empty() {
            query.push(("profile", profile.to_owned()));
        }
        let mut method = Method::GET;
        let mut body = None;
        match self {
            Self::Content => query.push(("name", key.into())),
            Self::Preview => query.push(("identifier", key.into())),
            Self::Search => {
                query.extend([("q", key.into()), ("source", "all".into()), ("limit", "50".into())])
            }
            Self::Toggle(enabled) => {
                method = Method::PUT;
                body = Some(json!({"name": key, "enabled": enabled}));
            }
            Self::Install | Self::Uninstall | Self::Update => {
                method = Method::POST;
                body = Some(match self {
                    Self::Install => json!({"identifier": key}),
                    Self::Uninstall => json!({"name": key}),
                    _ => json!({}),
                });
            }
            Self::Installed | Self::Official | Self::Updates => {}
        }
        Request { method, path: self.path(), query, body }
    }

    pub async fn run(self, gateway: Gateway, profile: String, key: String) -> Result<Reply, Failure> {
        let request = self.request(&profile, &key);
        let timeout = if self == Self::Updates { 120 } else { 45 };
        let response = gateway
            .api_request_builder(request.method, request.path, &request.query, request.body)
            .await?
            .timeout(Duration::from_secs(timeout))
            .send()
            .await
            .map_err(|_| Failure::Failed)?;
        let value = Gateway::api_response(response).await?;
        match self {
            Self::Install | Self::Uninstall | Self::Update => {
                if value["ok"] != true {
                    return Err(Failure::Failed);
                }
                let job = Job::from_start(&value).ok_or(Failure::Unconfirmed)?;
                tokio::time::timeout(Duration::from_secs(300), job.wait(&gateway, &request.query))
                    .await
                    .map_err(|_| Failure::Unconfirmed)??;
                Ok(Reply::Completed)
            }
            _ => self.decode(&key, value),
        }
    }

    fn decode(self, key: &str, mut value: Value) -> Result<Reply, Failure> {
        match self {
            Self::Installed | Self::Official | Self::Search => {
                let rows = match self {
                    Self::Official => value.get_mut("skills").ok_or(Failure::Failed)?.take(),
                    Self::Search => value.get_mut("results").ok_or(Failure::Failed)?.take(),
                    _ => value.take(),
                };
                let mut rows: Vec<Entry> = decode(rows)?;
                for row in &mut rows {
                    if self == Self::Installed {
                        if row.provenance.as_deref() == Some("hub") {
                            row.installed_name = Some(row.name.clone());
                        }
                    } else if self == Self::Search {
                        // ClawHub search returns bare slugs. Use the same scoped identifier
                        // for lock lookup, preview and installation, even on name collisions.
                        if row.source.as_deref() == Some("clawhub")
                            && !row.identifier.is_empty()
                            && !row.identifier.contains('/')
                        {
                            row.identifier = format!("clawhub/{}", row.identifier);
                        }
                        let lock = &value["installed"][&row.identifier];
                        row.installed = lock.is_object();
                        row.installed_name =
                            lock["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                    }
                }
                if self == Self::Installed {
                    rows.sort_by_cached_key(|row| row.name.to_lowercase());
                }
                let partial = value["timed_out"].as_array().is_some_and(|sources| !sources.is_empty());
                Ok(Reply::List(rows, partial))
            }
            Self::Preview | Self::Content => Ok(Reply::Document(decode(value)?)),
            Self::Updates => {
                #[derive(Deserialize)]
                struct Update {
                    name: String,
                }
                let updates: Vec<Update> = decode(value.get_mut("updates").ok_or(Failure::Failed)?.take())?;
                Ok(Reply::Updates(updates.into_iter().map(|u| u.name).collect()))
            }
            Self::Toggle(enabled)
                if value["ok"] == true && value["name"] == key && value["enabled"] == enabled =>
            {
                Ok(Reply::Toggled)
            }
            _ => Err(Failure::Failed),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Failure> {
    serde_json::from_value(value).map_err(|_| Failure::Failed)
}

// The hub POST only starts a process. In particular, "skills-update" is a
// shared action name, so a different process's exit must never confirm ours.
struct Job<'a> {
    name: &'a str,
    pid: u64,
}

impl<'a> Job<'a> {
    fn from_start(value: &'a Value) -> Option<Self> {
        let name = value["name"].as_str()?;
        if !name.starts_with("skills-") || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        Some(Self { name, pid: value["pid"].as_u64()? })
    }

    fn finished(&self, status: &Value) -> Result<bool, Failure> {
        if status["name"] != self.name || status["pid"] != self.pid {
            return Err(Failure::Unconfirmed);
        }
        match (status["running"].as_bool(), status["exit_code"].as_i64()) {
            (Some(true), _) => Ok(false),
            (Some(false), Some(0)) => Ok(true),
            (Some(false), Some(_)) => Err(Failure::Failed),
            _ => Err(Failure::Unconfirmed),
        }
    }

    async fn wait(&self, gateway: &Gateway, scope: &[(&str, String)]) -> Result<(), Failure> {
        let path = format!("api/actions/{}/status", self.name);
        let mut query = scope.to_vec();
        query.push(("lines", "1".into()));
        loop {
            let status =
                gateway.api(Method::GET, &path, &query, None).await.map_err(|_| Failure::Unconfirmed)?;
            if self.finished(&status)? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_keep_identifiers_in_query_parameters_and_scope_separate() {
        let request = Action::Content.request("work", "team/one & two");
        assert_eq!(request.method, Method::GET);
        assert_eq!(request.path, "api/skills/content");
        assert_eq!(request.query, [("profile", "work".into()), ("name", "team/one & two".into())]);
        let preview = Action::Preview.request("", "org/repo#skill");
        assert_eq!(preview.query, [("identifier", "org/repo#skill".into())]);
        let search = Action::Search.request("", "git & rust");
        assert_eq!(
            search.query,
            [("q", "git & rust".into()), ("source", "all".into()), ("limit", "50".into())]
        );
    }

    #[test]
    fn writes_distinguish_install_identifier_from_local_name_and_bulk_update() {
        let toggle = Action::Toggle(false).request("work", "local");
        assert_eq!(toggle.method, Method::PUT);
        assert_eq!(toggle.body, Some(json!({"name":"local","enabled":false})));
        for (action, key, body) in [
            (Action::Install, "org/remote", json!({"identifier":"org/remote"})),
            (Action::Uninstall, "local", json!({"name":"local"})),
            (Action::Update, "", json!({})),
        ] {
            let request = action.request("work", key);
            assert_eq!(request.query, [("profile", "work".into())]);
            assert_eq!(request.method, Method::POST);
            assert_eq!(request.body, Some(body));
        }
        let reply = json!({"ok":true, "name":"local", "enabled":false});
        assert!(Action::Toggle(true).decode("local", reply.clone()).is_err());
        assert!(Action::Toggle(false).decode("other", reply.clone()).is_err());
        assert!(matches!(Action::Toggle(false).decode("local", reply), Ok(Reply::Toggled)));
    }

    #[test]
    fn only_hub_installs_offer_removal_and_disabled_rows_are_kept() {
        let rows = json!([
            {"name":"z", "provenance":"external", "enabled":true},
            {"name":"a", "category":null, "provenance":"hub", "enabled":false},
            {"name":"b", "provenance":"bundled", "enabled":true}
        ]);
        let Reply::List(rows, false) = Action::Installed.decode("", rows).unwrap() else { panic!() };
        assert_eq!(rows[0].enabled, Some(false));
        assert_eq!(rows[0].installed_name.as_deref(), Some("a"));
        assert!(rows[1..].iter().all(|row| row.installed_name.is_none()));
    }

    #[test]
    fn catalog_and_search_use_their_own_install_markers() {
        let catalog =
            json!({"skills":[{"name":"local","identifier":"official/tools/local","installed":true}]});
        let Reply::List(rows, false) = Action::Official.decode("", catalog).unwrap() else { panic!() };
        assert!(rows[0].installed);
        let results = json!({
            "results":[
                {"name":"same","identifier":"same","source":"clawhub"},
                {"name":"same","identifier":"other/same","source":"github"}
            ],
            "installed":{"clawhub/same":{"name":"installed-as"}},
            "timed_out":["other"]
        });
        let Reply::List(rows, true) = Action::Search.decode("", results).unwrap() else { panic!() };
        assert_eq!(rows[0].identifier, "clawhub/same");
        assert_eq!(rows[0].installed_name.as_deref(), Some("installed-as"));
        assert!(!rows[1].installed);
        assert!(rows[1].installed_name.is_none());
    }

    #[test]
    fn installed_and_preview_documents_preserve_the_raw_instructions() {
        let text = "---\nname: test\n---\n# Heading\n";
        let Reply::Document(local) = Action::Content.decode("test", json!({"content":text})).unwrap() else {
            panic!()
        };
        let preview = json!({"skill_md":text, "files":["SKILL.md", "extra.txt"]});
        let Reply::Document(hub) = Action::Preview.decode("org/test", preview).unwrap() else { panic!() };
        assert_eq!(local.content, text);
        assert_eq!(hub.content, local.content);
        assert_eq!(hub.files, ["SKILL.md", "extra.txt"]);
        let updates = json!({"updates":[{"name":"test","identifier":"org/test"}]});
        let Reply::Updates(names) = Action::Updates.decode("", updates).unwrap() else { panic!() };
        assert_eq!(names, ["test"]);
    }

    #[test]
    fn only_a_clean_exit_for_the_started_process_confirms_the_change() {
        let start = json!({"ok":true, "name":"skills-update", "pid":123});
        let job = Job::from_start(&start).unwrap();
        let mut status = json!({"name":"skills-update", "pid":123, "running":true, "exit_code":null});
        assert_eq!(job.finished(&status), Ok(false));
        status["running"] = json!(false);
        assert_eq!(job.finished(&status), Err(Failure::Unconfirmed));
        status["exit_code"] = json!(1);
        assert_eq!(job.finished(&status), Err(Failure::Failed));
        status["exit_code"] = json!(0);
        assert_eq!(job.finished(&status), Ok(true));
        status["pid"] = json!(456);
        assert_eq!(job.finished(&status), Err(Failure::Unconfirmed));
        assert!(Job::from_start(&json!({"name":"skills-../bad","pid":1})).is_none());
    }
}
