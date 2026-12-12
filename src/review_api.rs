use std::{collections::HashSet, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use reqwest::{Method, StatusCode, header::ALLOW};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::{ChangedFile, FileList, Mode, WorkspaceScope};
use crate::{
    gateway::{Gateway, missing_rest_method},
    i18n::text as tr,
};

pub const STAGE: &str = "api/git/review/stage";
pub const UNSTAGE: &str = "api/git/review/unstage";
pub const REVERT: &str = "api/git/review/revert";
pub const CONTEXT: &str = "api/git/review/commit-context";
pub const COMMIT: &str = "api/git/review/commit";
pub const PUSH: &str = "api/git/review/push";
pub const CREATE: &str = "api/git/review/create-pr";
const PR_LIST: &str = "api/git/review/pr-list";

pub type Routes = HashSet<&'static str>;

#[derive(Clone)]
pub enum Action {
    Stage(Option<String>),
    Unstage(Option<String>),
    Revert(Option<String>),
    Commit(String),
    Push,
    Create,
}

impl Action {
    pub fn route(&self) -> &'static str {
        match self {
            Self::Stage(_) => STAGE,
            Self::Unstage(_) => UNSTAGE,
            Self::Revert(_) => REVERT,
            Self::Commit(_) => COMMIT,
            Self::Push => PUSH,
            Self::Create => CREATE,
        }
    }

    fn body(&self, root: &str) -> Result<Value> {
        let mut body = json!({"path": root});
        match self {
            Self::Stage(Some(path)) | Self::Unstage(Some(path)) | Self::Revert(Some(path)) => {
                // GitFileBody passes this directly to Git. An empty path means ALL
                // files, and a pathspec like "*" would match unrelated files.
                ensure!(valid_file(path), tr("无效的 Git 文件路径"));
                body["file"] = if path.starts_with(':') || path.contains(['*', '?', '[', '\\']) {
                    json!(format!(":(literal){path}"))
                } else {
                    json!(path)
                };
            }
            Self::Commit(message) => {
                ensure!(!message.trim().is_empty(), tr("请输入提交说明"));
                body["message"] = json!(message.trim());
                body["push"] = json!(false);
            }
            _ => {}
        }
        Ok(body)
    }
}

pub fn valid_file(path: &str) -> bool {
    // Porcelain can group an untracked directory into a single "dir/" row.
    let path = path.strip_suffix('/').unwrap_or(path);
    !path.contains('\0') && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
}

#[derive(Clone, Deserialize, PartialEq)]
pub struct CommitContext {
    pub diff: String,
    pub recent: String,
}

pub enum Reply {
    Created(String),
    Done,
}

#[derive(Clone)]
pub struct Repo {
    gateway: Gateway,
    scope: WorkspaceScope,
    root: String,
}

impl Repo {
    pub fn new(gateway: Gateway, scope: WorkspaceScope, root: String) -> Self {
        Self {
            gateway,
            scope,
            root,
        }
    }

    fn profile(&self) -> Vec<(&'static str, String)> {
        if self.scope.profile.is_empty() {
            vec![]
        } else {
            vec![("profile", self.scope.profile.clone())]
        }
    }

    // FastAPI responds to a plain OPTIONS request with 405 and Allow for
    // the matching route. The dashboard's catch-all only advertises GET.
    async fn advertised(&self, route: &str) -> Result<bool> {
        let response = self
            .gateway
            .api_request_builder(Method::OPTIONS, route, &self.profile(), None)
            .await?
            .send()
            .await?;
        Ok(
            (response.status() == StatusCode::METHOD_NOT_ALLOWED || response.status().is_success())
                && response
                    .headers()
                    .get_all(ALLOW)
                    .iter()
                    .any(|header| header.to_str().is_ok_and(|value| allows_post(value))),
        )
    }

    pub async fn routes(&self) -> Routes {
        let checks = [STAGE, UNSTAGE, REVERT, COMMIT, PUSH, CREATE].map(|route| async move {
            self.advertised(route)
                .await
                .unwrap_or(false)
                .then_some(route)
        });
        futures_util::future::join_all(checks)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    async fn get(&self, route: &str) -> Result<Value> {
        self.scope
            .get(
                &self.gateway,
                route,
                vec![("path", self.root.clone())],
                false,
            )
            .await
    }

    async fn post(&self, route: &str, body: Value) -> Result<Value> {
        let response = self
            .gateway
            .api_request_builder(Method::POST, route, &self.profile(), Some(body))
            .await?
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| e.without_url())?;
        if response.status() == StatusCode::BAD_REQUEST {
            let detail = response.json::<Value>().await.unwrap_or_default();
            let reason = detail["detail"].as_str().unwrap_or_default().trim();
            if !reason.is_empty() {
                bail!("{}", reason.chars().take(512).collect::<String>());
            }
            bail!(tr("Git 操作失败"));
        }
        Gateway::api_response(response).await
    }

    pub async fn branch(&self) -> Option<String> {
        let value = self.get("api/git/status").await.ok()?;
        let branch = value["branch"].as_str()?;
        (value["detached"] != true && !branch.is_empty() && branch != "HEAD")
            .then(|| branch.to_owned())
    }

    pub async fn pull_request(&self, branch: &str) -> Option<PullRequest> {
        let info = self.get("api/git/review/ship-info").await.ok()?;
        if info["ghReady"] != true {
            return None;
        }
        if info["pr"].is_object() {
            return PullRequest::existing(&info["pr"]);
        }
        // ship-info checks the CLI login. pr-list also checks that this repo
        // has a GitHub remote and resolves PRs for the actual branch.
        match self
            .post(PR_LIST, json!({"path": self.root, "branches": [branch]}))
            .await
        {
            Ok(list) => from_list(&list, branch),
            Err(error) if missing_rest_method(&error) => Some(PullRequest::Create),
            Err(_) => None,
        }
    }

    pub async fn context(&self) -> Result<CommitContext> {
        serde_json::from_value(self.get(CONTEXT).await?).context(tr("无法读取提交预览"))
    }

    pub async fn run(
        &self,
        action: Action,
        preview: Option<CommitContext>,
        files: Vec<ChangedFile>,
        branch: Option<String>,
    ) -> Result<Reply> {
        if matches!(
            action,
            Action::Push | Action::Create | Action::Commit(_) | Action::Revert(_)
        ) && branch.is_some()
            && self.branch().await != branch
        {
            bail!(tr("当前分支已更改，请刷新后重试"));
        }
        if matches!(action, Action::Commit(_) | Action::Revert(_)) {
            // The gateway implicitly stages everything if the index is empty.
            // Don't submit a stale preview after a change to the staging area.
            let value = self
                .scope
                .get(
                    &self.gateway,
                    "api/git/review/list",
                    vec![
                        ("path", self.root.clone()),
                        ("scope", Mode::Working.scope().into()),
                    ],
                    false,
                )
                .await?;
            let list: FileList =
                serde_json::from_value(value).context(tr("网关未返回有效工作区变更"))?;
            ensure!(list.files == files, tr("工作区变更已更新，请重新审查"));
        }
        if matches!(action, Action::Commit(_)) {
            ensure!(
                Some(self.context().await?) == preview,
                tr("工作区变更已更新，请重新审查")
            );
        }
        let result = self.post(action.route(), action.body(&self.root)?).await?;
        decode(&action, result)
    }
}

fn allows_post(value: &str) -> bool {
    value
        .split(',')
        .any(|method| method.trim().eq_ignore_ascii_case("POST"))
}

fn pr_url(value: &Value) -> Option<String> {
    let url = Url::parse(value["url"].as_str()?.trim()).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn decode(action: &Action, result: Value) -> Result<Reply> {
    if matches!(action, Action::Create) {
        return pr_url(&result)
            .map(Reply::Created)
            .context(tr("网关未返回有效的拉取请求链接"));
    }
    ensure!(result["ok"] == true, tr("网关未确认 Git 操作"));
    Ok(Reply::Done)
}

pub enum PullRequest {
    Create,
    Open {
        url: String,
        number: u64,
        state: String,
    },
}

impl PullRequest {
    fn existing(value: &Value) -> Option<Self> {
        Some(Self::Open {
            url: pr_url(value)?,
            number: value["number"].as_u64()?,
            state: value["state"].as_str()?.to_ascii_lowercase(),
        })
    }
}

fn from_list(list: &Value, branch: &str) -> Option<PullRequest> {
    if list["ghReady"] != true {
        return None;
    }
    match list["prs"]
        .as_array()?
        .iter()
        .find(|pr| pr["branch"] == branch)
    {
        Some(pr) => PullRequest::existing(pr),
        None => Some(PullRequest::Create),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allow_explicit_post_routes() {
        assert!(!allows_post("GET, HEAD"));
        assert!(!allows_post("X-POST"));
        assert!(allows_post("POST"));
        assert!(allows_post("OPTIONS, POST"));
    }

    #[test]
    fn file_operations_distinguish_one_path_from_all_changes() {
        for (action, route) in [
            (Action::Stage as fn(Option<String>) -> Action, STAGE),
            (Action::Unstage, UNSTAGE),
            (Action::Revert, REVERT),
        ] {
            assert_eq!(action(None).route(), route);
            assert_eq!(action(None).body("/work").unwrap(), json!({"path":"/work"}));
            let one = |file: &str| action(Some(file.to_string())).body("/work");
            assert_eq!(
                one("a/b c").unwrap(),
                json!({"path":"/work","file":"a/b c"})
            );
            assert_eq!(one("*").unwrap()["file"], ":(literal)*");
            assert_eq!(one(":!foo").unwrap()["file"], ":(literal):!foo");
            assert_eq!(one("new/").unwrap()["file"], "new/");
            for path in ["", ".", "..", "../other", "/absolute", "a/../b", "/", "./"] {
                assert!(one(path).is_err());
            }
        }
    }

    #[test]
    fn commit_message_preserves_paragraphs_and_push_is_separate() {
        let commit = Action::Commit(" Subject\n\nBody\n".into());
        assert_eq!(commit.route(), COMMIT);
        assert_eq!(
            commit.body("/work").unwrap(),
            json!({
                "path":"/work","message":"Subject\n\nBody","push":false
            })
        );
        assert!(Action::Commit(" \n ".into()).body("/work").is_err());
        assert_eq!(Action::Push.body("/work").unwrap(), json!({"path":"/work"}));
        assert!(matches!(
            decode(&commit, json!({"ok":true})),
            Ok(Reply::Done)
        ));
        assert!(decode(&Action::Push, json!({"ok":false})).is_err());
        assert!(decode(&Action::Revert(None), json!({})).is_err());
    }

    #[test]
    fn pull_requests_require_readiness_and_match_the_current_branch() {
        let mut list = json!({"ghReady":false,"prs":[
            {"branch":"topic","number":7,"state":"OPEN","url":"https://github.com/org/repo/pull/7"}
        ]});
        assert!(from_list(&list, "topic").is_none());
        list["ghReady"] = json!(true);
        assert!(matches!(from_list(&list, "topic"),
            Some(PullRequest::Open { number: 7, state, .. }) if state == "open"));
        assert!(matches!(
            from_list(&list, "other"),
            Some(PullRequest::Create)
        ));
        assert!(from_list(&json!({"ghReady":true}), "topic").is_none());
    }

    #[test]
    fn only_browser_safe_links_are_opened() {
        for url in [
            "",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://user:pass@example.org/",
        ] {
            let value = json!({"number":3, "state":"OPEN", "url":url});
            assert!(PullRequest::existing(&value).is_none());
            assert!(decode(&Action::Create, value).is_err());
        }
        let url = "https://git.example.org/org/repo/pull/3";
        assert!(matches!(decode(&Action::Create, json!({"url":url})),
            Ok(Reply::Created(link)) if link == url));
    }
}
