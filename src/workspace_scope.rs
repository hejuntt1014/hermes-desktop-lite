use crate::i18n::text as tr;

use anyhow::{Result, bail};
use gpui::SharedString;
use reqwest::{Method, StatusCode, header::ALLOW};
use serde_json::Value;

use crate::{gateway::Gateway, session::string};

use super::{
    Desktop,
    remote_refs::{gateway_path, scoped_path},
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct WorkspaceScope {
    pub session: String,
    pub profile: String,
    pub cwd: SharedString,
}

impl Desktop {
    pub(super) fn active_workspace_scope(&self) -> Option<WorkspaceScope> {
        let mut scope = self.workspace_scope_for(self.selected.as_deref().unwrap_or_default())?;
        if self.selected.is_none() {
            let draft = self.key();
            if let Some(path) = self
                .workspace()
                .and_then(|ws| ws.draft_launch.get(&draft))
                .and_then(|launch| launch.cwd.as_deref())
                .or_else(|| self.draft_project(&draft)?.primary_path.as_deref())
            {
                scope.cwd = path.to_owned().into();
            }
        }
        Some(scope)
    }

    pub(super) fn workspace_scope_for(&self, session: &str) -> Option<WorkspaceScope> {
        let info = self.sessions.get(session);
        if !session.is_empty()
            && info.is_none_or(|session| session.cwd.is_empty() && !session.attached)
        {
            return None;
        }
        let profile = info
            .map(|info| info.profile.clone())
            .filter(|profile| !profile.is_empty())
            .unwrap_or_else(|| self.active_profile().to_owned());
        Some(WorkspaceScope {
            session: session.to_owned(),
            profile,
            cwd: info.map(|info| info.cwd.clone()).unwrap_or_default(),
        })
    }
}

impl WorkspaceScope {
    pub(super) async fn file_path(&self, gateway: &Gateway, path: &str) -> Result<String> {
        if gateway_path(path, false) {
            return Ok(path.to_owned());
        }
        let cwd = self.root(gateway).await?;
        Ok(scoped_path(&cwd, path).into_owned())
    }

    pub(super) async fn root(&self, gateway: &Gateway) -> Result<String> {
        if !self.cwd.is_empty() {
            return Ok(self.cwd.to_string());
        }
        let value = self
            .get(gateway, "api/fs/default-cwd", Vec::new(), false)
            .await?;
        let path = string(&value, "cwd");
        if path.is_empty() {
            bail!(tr("网关没有提供工作区目录"));
        }
        Ok(path.to_owned())
    }

    pub(super) fn profile_query(&self) -> Vec<(&'static str, String)> {
        if self.profile.is_empty() {
            vec![]
        } else {
            vec![("profile", self.profile.clone())]
        }
    }

    // FastAPI responds to a plain OPTIONS request with 405 and Allow for
    // the matching route. The dashboard's catch-all only advertises GET.
    pub(super) async fn advertises_post(&self, gateway: &Gateway, route: &str) -> Result<bool> {
        let response = gateway
            .api_request_builder(Method::OPTIONS, route, &self.profile_query(), None)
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

    pub(super) async fn get(
        &self,
        gateway: &Gateway,
        endpoint: &str,
        mut params: Vec<(&str, String)>,
        session: bool,
    ) -> Result<Value> {
        if !self.profile.is_empty() {
            params.push(("profile", self.profile.clone()));
        }
        if session && !self.session.is_empty() {
            params.push(("session_id", self.session.clone()));
        }
        gateway
            .api(reqwest::Method::GET, endpoint, &params, None)
            .await
    }
}

pub(super) struct WorkspaceRequest {
    pub _task: gpui::Task<()>,
    pub abort: tokio::task::AbortHandle,
}

impl Drop for WorkspaceRequest {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

fn allows_post(value: &str) -> bool {
    value
        .split(',')
        .any(|method| method.trim().eq_ignore_ascii_case("POST"))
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
}
