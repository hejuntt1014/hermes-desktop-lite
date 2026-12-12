use std::collections::{HashMap, HashSet};

use gpui::{AppContext, Context, Entity, FocusHandle, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Call, Desktop, rpc_error};
use crate::{
    i18n::text as tr,
    session::{Summary, string},
    settings::{ChatTab, DraftProject},
};

pub(super) const LIST: &str = "projects.list";
pub(super) const GET: &str = "projects.get";
pub(super) const CREATE: &str = "projects.create";
pub(super) const UPDATE: &str = "projects.update";
pub(super) const DELETE: &str = "projects.delete";
pub(super) const ARCHIVE: &str = "projects.archive";
pub(super) const ADD: &str = "projects.add_folder";
pub(super) const REMOVE: &str = "projects.remove_folder";
pub(super) const PRIMARY: &str = "projects.set_primary";
pub(super) const ACTIVE: &str = "projects.set_active";
const TREE: &str = "projects.tree";
const SESSIONS: &str = "projects.project_sessions";

#[derive(Clone, Deserialize)]
pub(super) struct Folder {
    pub path: String,
    #[serde(default)]
    pub is_primary: bool,
}

#[derive(Clone, Deserialize)]
pub(super) struct Project {
    pub id: String,
    pub name: String,
    pub primary_path: Option<String>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Default)]
pub(super) struct Page {
    pub rows: Vec<Summary>,
    pub cursor: Option<String>,
}

impl Page {
    fn read(&mut self, node: &Value, profile: &str, append: bool) {
        if !append {
            self.rows.clear();
        }
        let mut seen: HashSet<_> = self.rows.iter().map(|row| row.id.clone()).collect();
        // The overview has previews, while drill-in hydrates each repo's lanes.
        let lanes = array(&node["repos"])
            .iter()
            .flat_map(|repo| array(&repo["groups"]))
            .flat_map(|group| array(&group["sessions"]));
        for raw in lanes
            .chain(array(&node["shelfSessions"]))
            .chain(array(&node["previewSessions"]))
        {
            let Some(mut row) = Summary::from_wire(raw) else {
                continue;
            };
            if !profile.is_empty() && !row.profile.is_empty() && row.profile != profile {
                continue;
            }
            if row.profile.is_empty() {
                row.profile = profile.to_owned();
            }
            if seen.insert(row.id.clone()) {
                self.rows.push(row);
            }
        }
        self.rows
            .sort_by_key(|row| std::cmp::Reverse(row.updated_at));
        self.cursor = node["nextCursor"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) struct Request {
    method: &'static str,
    serial: u64,
    append: bool,
}

pub(super) struct Dialog {
    pub method: &'static str,
    pub id: String,
    pub field: Entity<InputState>,
    pub folder: Entity<InputState>,
    pub error: Option<String>,
    focus: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Default)]
pub(super) struct Projects {
    pub profile: String,
    pub items: Vec<Project>,
    pub active: String,
    pub ready: bool,
    pub collapsed: bool,
    pub show_archived: bool,
    pub expanded: Option<String>,
    pub page: Page,
    pub counts: HashMap<String, u64>,
    pub dialog: Option<Dialog>,
    pub membership: Option<bool>,
    pub patch_unavailable: bool,
    pub filed: HashSet<String>,
    paged: bool,
    missing: HashSet<&'static str>,
    // Only the latest request for each method can change the visible profile.
    pending: HashMap<&'static str, u64>,
}

impl Projects {
    pub fn new(paged: bool) -> Self {
        Self {
            paged,
            ..Self::default()
        }
    }

    pub fn available(&self, method: &str) -> bool {
        !self.missing.contains(method)
    }

    pub fn loading(&self) -> bool {
        self.pending.contains_key(SESSIONS)
    }

    pub fn busy(&self) -> bool {
        self.pending
            .keys()
            .any(|&method| !matches!(method, LIST | TREE | SESSIONS))
    }

    pub fn get(&self, id: &str) -> Option<&Project> {
        self.items.iter().find(|p| p.id == id)
    }

    pub fn can_browse(&self) -> bool {
        self.available(SESSIONS)
    }

    pub fn can_move(&self) -> bool {
        self.ready && !self.patch_unavailable && self.membership == Some(true)
    }

    pub fn observe_membership(&mut self, rows: &[Value]) {
        // A present null means automatic folder inference. Older gateways omit the key.
        if !rows.is_empty() {
            self.membership = Some(rows.iter().any(|row| row.get("project_id").is_some()));
        }
    }

    fn overview(&mut self, result: &Value) {
        self.counts.clear();
        self.filed.clear();
        for node in array(&result["projects"]) {
            let id = string(node, "id");
            if !self.get(id).is_some_and(|p| !p.archived) {
                continue;
            }
            self.counts
                .insert(id.to_owned(), node["sessionCount"].as_u64().unwrap_or(0));
            self.filed.extend(
                array(&node["sessionIds"])
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
            if self.membership.is_none() {
                self.observe_membership(array(&node["previewSessions"]));
            }
        }
    }

    fn take_request(&mut self, request: &Request) -> bool {
        if self.pending.get(request.method) != Some(&request.serial) {
            return false;
        }
        self.pending.remove(request.method);
        true
    }
}

pub(super) fn membership_patch(project: Option<&str>) -> Value {
    let edit = match project {
        Some(id) => json!({"state":"assigned", "project_id":id}),
        None => json!({"state":"detached"}),
    };
    json!({"project_membership":edit})
}

// Legacy session.create only accepts the folder. Keep the assignment with
// the request so switching tabs while it runs cannot change its destination.
pub(super) fn apply_launch(
    params: &mut Value,
    project: &DraftProject,
    canonical: bool,
    membership: Option<bool>,
) -> Option<String> {
    if canonical && membership != Some(false) {
        params["project_id"] = json!(project.id);
    }
    if let Some(path) = project.primary_path.as_deref().filter(|s| !s.is_empty()) {
        params["cwd"] = json!(path);
        params["cwd_explicit"] = json!(true);
    }
    (!canonical && membership == Some(true)).then(|| project.id.clone())
}

impl Desktop {
    pub(super) fn draft_project(&self, draft: &str) -> Option<&DraftProject> {
        let workspace = self.workspace()?;
        workspace
            .tabs
            .iter()
            .chain(&workspace.closed_tabs)
            .find(|tab| tab.id == draft && tab.is_draft())?
            .project
            .as_ref()
    }

    pub(super) fn new_project_chat(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.get(id).filter(|p| !p.archived) else {
            return;
        };
        let mut tab = ChatTab::draft();
        tab.project = Some(DraftProject {
            id: project.id.clone(),
            primary_path: project.primary_path.clone(),
        });
        tab.title = format!("{} · {}", tr("新会话"), project.name);
        if self.projects.expanded.as_deref() != Some(id) {
            self.toggle_project(id, cx);
        }
        self.open_draft_tab(tab, window, cx);
    }

    pub(super) fn scope_projects(&mut self, profile: &str) {
        if self.projects.profile != profile {
            self.projects = Projects {
                profile: profile.to_owned(),
                paged: self.projects.paged,
                patch_unavailable: self.projects.patch_unavailable,
                missing: std::mem::take(&mut self.projects.missing),
                ..Default::default()
            };
            self.sidebar_list.invalidate();
        }
        if !self.projects.ready && !self.projects.pending.contains_key(LIST) {
            self.project_call(LIST, json!({}));
        }
    }

    pub(super) fn project_call(&mut self, method: &'static str, mut params: Value) {
        if self.projects.profile != self.active_profile() || !self.projects.available(method) {
            return;
        }
        if !self.projects.profile.is_empty() {
            params["profile"] = json!(self.projects.profile);
        }
        let serial = self.request_id.wrapping_add(1);
        let request = Request {
            method,
            serial,
            append: params["cursor"].is_string(),
        };
        if self.call(method, params, Call::Projects(request)) {
            self.projects.pending.insert(method, serial);
            self.sidebar_list.invalidate();
        }
    }

    pub(super) fn refresh_project_tree(&mut self) {
        if !self.projects.items.iter().any(|p| !p.archived) {
            self.projects.filed.clear();
            self.projects.counts.clear();
            return;
        }
        // The unpaged overview includes all claimed sessionIds in the window.
        // A paged overview would only return the preview IDs.
        self.project_call(TREE, json!({"preview_limit":1}));
        if self.projects.expanded.is_some() {
            self.load_project_sessions(false);
        }
    }

    pub(super) fn load_project_sessions(&mut self, append: bool) {
        let Some(id) = &self.projects.expanded else {
            return;
        };
        let mut params = json!({"project_id":id});
        if self.projects.paged {
            params["limit"] = json!(if append {
                50
            } else {
                self.projects.page.rows.len().clamp(50, 200)
            });
            if append {
                params["cursor"] = json!(self.projects.page.cursor);
            }
        }
        self.project_call(SESSIONS, params);
    }

    pub(super) fn toggle_project(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.projects.can_browse() {
            return;
        }
        let collapse = self.projects.expanded.as_deref() == Some(id);
        self.projects.expanded = (!collapse).then(|| id.to_owned());
        self.projects.page = Page::default();
        self.projects.pending.remove(SESSIONS);
        if !collapse {
            self.load_project_sessions(false);
        }
        self.sidebar_list.invalidate();
        cx.notify();
    }

    pub(super) fn project_lost(&mut self, request: Request, timeout: bool) {
        if self.projects.take_request(&request) && timeout {
            self.project_error(request.method, tr("未收到网关确认").to_owned());
        }
    }

    fn project_error(&mut self, method: &str, message: String) {
        if matches!(method, TREE | SESSIONS) {
            // A failed tree must never hide conversations from the ordinary list.
            self.projects.filed.clear();
        }
        if method == SESSIONS {
            self.projects.expanded = None;
        }
        if method != TREE && (method != LIST || self.projects.ready) {
            if let Some(dialog) = self.projects.dialog.as_mut() {
                dialog.error = Some(message);
            } else {
                self.banner = Some(message.into());
            }
        }
        self.sidebar_list.invalidate();
    }

    pub(super) fn project_response(
        &mut self,
        request: Request,
        result: &Value,
        error: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.projects.take_request(&request) || self.projects.profile != self.active_profile() {
            return;
        }
        self.sidebar_list.invalidate();
        let method = request.method;
        if let Some(error) = error {
            if error["code"] == -32601 {
                self.projects.missing.insert(method);
                if matches!(method, LIST | TREE | GET) {
                    return;
                }
            }
            self.project_error(method, rpc_error(error));
            return;
        }
        match method {
            LIST | ARCHIVE | DELETE => {
                let Ok(items) = serde_json::from_value::<Vec<Project>>(result["projects"].clone())
                else {
                    self.project_error(method, tr("未收到网关确认").to_owned());
                    return;
                };
                self.projects.items = items;
                self.projects.ready = true;
                self.projects.active = string(result, "active_id").to_owned();
                if self
                    .projects
                    .expanded
                    .as_ref()
                    .is_some_and(|id| !self.projects.get(id).is_some_and(|p| !p.archived))
                {
                    self.projects.expanded = None;
                    self.projects.page = Page::default();
                    self.projects.pending.remove(SESSIONS);
                }
                if method != LIST {
                    self.projects.pending.remove(LIST);
                    self.close_project_dialog(window, cx);
                }
                self.projects.pending.remove(TREE);
                self.refresh_project_tree();
            }
            ACTIVE => {
                self.projects.pending.remove(LIST);
                self.projects.active = string(result, "active_id").to_owned();
            }
            TREE => self.projects.overview(result),
            SESSIONS => {
                let node = &result["project"];
                if node.is_null() || node["id"].as_str() == self.projects.expanded.as_deref() {
                    self.projects
                        .page
                        .read(node, &self.projects.profile, request.append);
                }
            }
            _ => {
                let Ok(project) = serde_json::from_value::<Project>(result["project"].clone())
                else {
                    self.project_error(method, tr("未收到网关确认").to_owned());
                    return;
                };
                if let Some(existing) = self.projects.items.iter_mut().find(|p| p.id == project.id)
                {
                    *existing = project;
                } else {
                    self.projects.items.push(project);
                }
                if method == GET {
                    return;
                }
                self.projects.pending.remove(LIST);
                if matches!(method, CREATE | UPDATE) {
                    self.projects.collapsed = false;
                    self.close_project_dialog(window, cx);
                } else if let Some(dialog) = &mut self.projects.dialog {
                    dialog.error = None;
                    if method == ADD {
                        dialog
                            .folder
                            .update(cx, |field, cx| field.set_value("", window, cx));
                    }
                }
                self.refresh_project_tree();
            }
        }
    }

    pub(super) fn open_project_dialog(
        &mut self,
        method: &'static str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.projects.busy() || self.projects.dialog.is_some() || self.out.is_none() {
            return;
        }
        let focus = window.focused(cx);
        let name = self
            .projects
            .get(id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("项目名称"))
                .default_value(name)
        });
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder(tr("网关上的文件夹路径")));
        let subscriptions = [&field, &folder]
            .into_iter()
            .map(|field| {
                cx.subscribe_in(field, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit_project_dialog(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                })
            })
            .collect();
        match method {
            DELETE => self.workspace_focus.focus(window, cx),
            GET => {
                self.project_call(GET, json!({"id":id}));
                folder.update(cx, |field, cx| field.focus(window, cx));
            }
            _ => field.update(cx, |field, cx| {
                field.focus(window, cx);
                field.select_all(window, cx);
            }),
        }
        self.projects.dialog = Some(Dialog {
            method,
            id: id.to_owned(),
            field,
            folder,
            focus,
            error: None,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    pub(super) fn close_project_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.projects.busy()
            && let Some(dialog) = self.projects.dialog.take()
        {
            dialog
                .focus
                .as_ref()
                .unwrap_or(&self.workspace_focus)
                .focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn submit_project_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui::EntityInputHandler;
        let Some(dialog) = self
            .projects
            .dialog
            .as_ref()
            .filter(|_| !self.projects.busy())
        else {
            return;
        };
        if [&dialog.field, &dialog.folder].iter().any(|input| {
            input.update(cx, |field, cx| {
                field.marked_text_range(window, cx).is_some()
            })
        }) {
            return;
        }
        let name = dialog.field.read(cx).value().trim().to_owned();
        let path = dialog.folder.read(cx).value().trim().to_owned();
        let id = &dialog.id;
        let (method, params) = match dialog.method {
            CREATE if !name.is_empty() => {
                let folders: Vec<_> = (!path.is_empty()).then_some(path).into_iter().collect();
                (CREATE, json!({"name":name,"folders":folders}))
            }
            UPDATE if !name.is_empty() => (UPDATE, json!({"id":id,"name":name})),
            GET if !path.is_empty() => (ADD, json!({"id":id,"path":path})),
            DELETE => (DELETE, json!({"id":id})),
            _ => return,
        };
        self.project_call(method, params);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_live_projects_claim_rows_in_the_sidebar() {
        let mut state = Projects::new(true);
        state.items = serde_json::from_value(json!([
            {"id":"p_one","name":"One","primary_path":"/one","folders":[{"path":"/one","is_primary":true}]},
            {"id":"p_old","name":"Old","archived":true}
        ])).unwrap();
        assert!(state.get("p_one").unwrap().folders[0].is_primary);
        state.overview(&json!({"projects":[
            {"id":"p_one","sessionCount":2,"sessionIds":["a","b"],"previewSessions":[{"id":"a","project_id":null}]},
            {"id":"p_old","sessionIds":["c"]},
            {"id":"/auto","isAuto":true,"sessionIds":["d"]},
            {"id":"home","isNoProject":true,"sessionIds":["e"]}
        ]}));
        assert_eq!(state.counts["p_one"], 2);
        assert_eq!(state.filed, HashSet::from(["a".to_owned(), "b".to_owned()]));
        assert_eq!(state.membership, Some(true));
        state.overview(&json!({"projects":[]}));
        assert!(state.filed.is_empty());
        assert!(state.counts.is_empty());
    }

    #[test]
    fn project_sessions_merge_lanes_and_shelf_across_pages_for_one_profile() {
        let mut page = Page::default();
        page.read(
            &json!({
                "repos":[{"groups":[
                    {"sessions":[{"id":"a","last_active":10,"profile":"agent"}]},
                    {"sessions":[{"id":"b","last_active":20},{"id":"other","profile":"foreign"}]}
                ]}],
                "shelfSessions":[{"id":"b"},{"id":"c","last_active":5}],
                "nextCursor":"next"
            }),
            "agent",
            false,
        );
        assert_eq!(page.cursor.as_deref(), Some("next"));
        page.read(
            &json!({"repos":[{"groups":[{"sessions":[{"id":"c"},{"id":"d","last_active":4}]}]}]}),
            "agent",
            true,
        );
        assert!(page.cursor.is_none());
        assert!(page.rows.iter().all(|r| r.profile == "agent"));
        assert_eq!(
            page.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b", "a", "c", "d"]
        );
        page.read(&Value::Null, "agent", false);
        assert!(page.rows.is_empty());
    }

    #[test]
    fn moves_require_membership_support_and_never_edit_cwd() {
        let mut state = Projects::default();
        state.observe_membership(&[json!({"id":"a"})]);
        assert_eq!(state.membership, Some(false));
        state.observe_membership(&[json!({"id":"a","project_id":null})]);
        state.observe_membership(&[]);
        assert_eq!(state.membership, Some(true));
        state.ready = true;
        assert!(state.can_move());
        state.patch_unavailable = true;
        assert!(!state.can_move());
        assert_eq!(
            membership_patch(Some("p")),
            json!({"project_membership":{"state":"assigned","project_id":"p"}})
        );
        assert_eq!(
            membership_patch(None),
            json!({"project_membership":{"state":"detached"}})
        );
    }

    #[test]
    fn draft_launch_distinguishes_folderless_and_legacy_projects() {
        let mut project = DraftProject {
            id: "p".into(),
            primary_path: None,
        };
        let mut params = json!({"profile":"agent"});
        assert_eq!(apply_launch(&mut params, &project, true, None), None);
        assert_eq!(params, json!({"profile":"agent","project_id":"p"}));
        project.primary_path = Some("/one".into());
        let mut params = json!({});
        assert_eq!(apply_launch(&mut params, &project, true, Some(true)), None);
        assert_eq!(
            params,
            json!({"project_id":"p","cwd":"/one","cwd_explicit":true})
        );
        let mut params = json!({});
        assert_eq!(
            apply_launch(&mut params, &project, false, Some(true)).as_deref(),
            Some("p")
        );
        assert_eq!(params, json!({"cwd":"/one","cwd_explicit":true}));
        let mut params = json!({});
        assert_eq!(apply_launch(&mut params, &project, true, Some(false)), None);
        assert_eq!(params, json!({"cwd":"/one","cwd_explicit":true}));
    }

    #[test]
    fn superseded_responses_do_not_consume_the_current_request() {
        let mut state = Projects::default();
        state.pending.insert(SESSIONS, 7);
        let request = |serial| Request {
            method: SESSIONS,
            serial,
            append: false,
        };
        assert!(!state.take_request(&request(6)));
        assert!(state.loading());
        assert!(state.take_request(&request(7)));
        assert!(!state.loading());
    }
}
