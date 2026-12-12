use anyhow::Context as _;
use gpui::{
    AppContext, Context, Div, Entity, EntityInputHandler, FocusHandle, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable,
    input::{InputEvent, InputState},
};
use serde_json::{Value, json};

use super::{
    Call, Desktop,
    projects::Projects,
    remote_refs::gateway_path,
    rpc_error,
    view::{control, icon_button, primary, symbol, text_field},
    workspace_files::{FileEntry, load_entries},
    workspace_scope::{WorkspaceRequest, WorkspaceScope},
};
use crate::{
    gateway::missing_rest_method,
    i18n::text as tr,
    icons,
    session::{Session, string},
    style::{INK, MUTED},
    theme::{ink, rgb},
};

pub(super) struct Picker {
    key: String,
    scope: WorkspaceScope,
    field: Entity<InputState>,
    focus: Option<FocusHandle>,
    _subscription: Subscription,
    directory: Option<String>,
    folders: Vec<FileEntry>,
    scroll: UniformListScrollHandle,
    job: Option<WorkspaceRequest>,
    saving: bool,
    error: Option<String>,
}

// These are gateway paths. The desktop and the gateway can run different OSes.
fn parent_folder(path: &str) -> Option<&str> {
    let windows = path.starts_with(r"\\") || path.as_bytes().get(1) == Some(&b':');
    let separator = |c| c == '/' || (windows && c == '\\');
    let path = path.trim_end_matches(separator);
    let end = path.rfind(separator)?;
    if path.starts_with(r"\\") && path[2..].split(separator).count() <= 2 {
        return None;
    }
    Some(
        if end == 0 || (windows && end == 2) || (end == 1 && path.starts_with('~')) {
            &path[..=end]
        } else {
            &path[..end]
        },
    )
}

fn project_paths(projects: &Projects, profile: &str) -> Vec<(String, String)> {
    if projects.profile != profile {
        return Vec::new();
    }
    let mut paths = Vec::new();
    for project in projects.items.iter().filter(|p| !p.archived) {
        let primary = project
            .primary_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                project
                    .folders
                    .iter()
                    .find(|f| f.is_primary)
                    .map(|f| f.path.as_str())
            });
        if let Some(path) = primary {
            paths.push((project.name.clone(), path.to_owned()));
        }
        for folder in &project.folders {
            if !folder.path.is_empty() && Some(folder.path.as_str()) != primary {
                let label =
                    crate::i18n::format_text!("{} · {}", "{} · {}", project.name, folder.path);
                paths.push((label, folder.path.clone()));
            }
        }
    }
    paths
}

fn change_request(
    scope: &WorkspaceScope,
    runtime: &str,
    cwd: &str,
    version: Option<(u64, u64)>,
) -> (&'static str, Value) {
    let (method, mut params) = match version {
        None => (
            "session.cwd.set",
            json!({"session_id": runtime, "cwd": cwd}),
        ),
        Some((revision, generation)) => (
            "session.mutate",
            json!({
                "session_id": scope.session, "request_id": uuid::Uuid::new_v4().to_string(),
                "expected_revision": revision, "expected_generation": generation,
                "operation": "workspace", "payload": {"cwd": cwd},
            }),
        ),
    };
    if !scope.profile.is_empty() {
        params["profile"] = json!(scope.profile);
    }
    (method, params)
}

fn apply_receipt(session: &mut Session, result: &Value) -> bool {
    let cwd = string(result, "cwd");
    if cwd.is_empty()
        || result["revision"]
            .as_u64()
            .zip(session.revision)
            .is_some_and(|(new, current)| new < current)
    {
        return false;
    }
    if let Some(generation) = result["execution_generation"].as_u64() {
        if generation < session.generation {
            return false;
        }
        session.generation = generation;
    }
    if let Some(revision) = result["revision"].as_u64() {
        session.revision = Some(revision);
    }
    session.cwd = cwd.to_owned().into();
    session.branch = string(result, "branch").to_owned().into();
    true
}

impl Desktop {
    pub(super) fn can_pick_cwd(&self) -> bool {
        if self.out.is_none() || self.cwd_unavailable || self.active_room().is_some() {
            return false;
        }
        if let Some(id) = &self.selected {
            return self.sessions.get(id).is_some_and(|session| {
                session.attached
                    && !session.loading
                    && !session.submitting
                    && !session.running
                    && !session.uncertain
                    && (self.canonical || !session.runtime.is_empty())
            });
        }
        let key = self.key();
        !self.creating()
            && self.workspace().is_some_and(|ws| {
                ws.tabs.iter().any(|tab| tab.id == key && tab.is_draft())
                    && !ws.pending_submissions.contains_key(&key)
            })
    }

    pub(super) fn open_cwd_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_pick_cwd()
            || self.cwd_picker.is_some()
            || self
                .pending
                .values()
                .any(|call| matches!(call, Call::ChangeCwd(_)))
        {
            return;
        }
        let Some(scope) = self.active_workspace_scope() else {
            return;
        };
        let focus = window.focused(cx);
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(tr("网关上的文件夹路径")));
        let subscription =
            cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.browse_cwd_input(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        field.update(cx, |field, cx| field.focus(window, cx));
        let path = scope.cwd.to_string();
        self.cwd_picker = Some(Picker {
            key: self.key(),
            scope,
            field,
            focus,
            _subscription: subscription,
            directory: None,
            folders: Vec::new(),
            scroll: Default::default(),
            job: None,
            saving: false,
            error: None,
        });
        self.browse_cwd(path, window, cx);
    }

    pub(super) fn close_cwd_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cwd_picker.as_ref().is_some_and(|p| !p.saving)
            && let Some(picker) = self.cwd_picker.take()
        {
            picker
                .focus
                .as_ref()
                .unwrap_or(&self.workspace_focus)
                .focus(window, cx);
            cx.notify();
        }
    }

    fn browse_cwd_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.cwd_picker else {
            return;
        };
        let Some(path) = picker.field.update(cx, |field, cx| {
            field
                .marked_text_range(window, cx)
                .is_none()
                .then(|| field.value().trim().to_owned())
        }) else {
            return;
        };
        self.browse_cwd(path, window, cx);
    }

    fn browse_cwd(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(gateway), Some(picker)) = (self.gateway.clone(), self.cwd_picker.as_mut()) else {
            return;
        };
        if picker.saving {
            return;
        }
        picker.job = None;
        picker.directory = None;
        picker.error = None;
        picker.folders.clear();
        picker.scroll = Default::default();
        cx.notify();
        if !path.is_empty() && (!gateway_path(&path, false) || path.starts_with("file://")) {
            picker.error = Some(tr("请输入完整的文件夹路径").to_owned());
            return;
        }
        picker
            .field
            .update(cx, |field, cx| field.set_value(path.clone(), window, cx));
        let scope = picker.scope.clone();
        let fetch = self.runtime.spawn(async move {
            let path = if path.is_empty() {
                // A missing default still permits browsing a pasted path or project.
                match scope.root(&gateway).await {
                    Err(error) if missing_rest_method(&error) => {
                        anyhow::bail!(tr("网关没有提供工作区目录"))
                    }
                    result => result?,
                }
            } else {
                path
            };
            let mut entries = load_entries(&gateway, &scope, &path).await?;
            entries.retain(|entry| entry.is_directory);
            Ok::<_, anyhow::Error>((path, entries))
        });
        let abort = fetch.abort_handle();
        let task = cx.spawn_in(window, async move |view, cx| {
            let result = fetch
                .await
                .context(tr("无法读取远程目录"))
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(picker) = this.cwd_picker.as_mut() else {
                    return;
                };
                picker.job = None;
                match result {
                    Ok((path, folders)) => {
                        if picker.field.read(cx).value().is_empty() {
                            picker
                                .field
                                .update(cx, |field, cx| field.set_value(path.clone(), window, cx));
                        }
                        picker.directory = Some(path);
                        picker.folders = folders;
                    }
                    Err(error) if missing_rest_method(&error) => this.cwd_unsupported(window, cx),
                    Err(error) => picker.error = Some(error.to_string()),
                }
                cx.notify();
            });
        });
        picker.job = Some(WorkspaceRequest { _task: task, abort });
    }

    fn cwd_ready(&self, picker: &Picker, cx: &Context<Self>) -> bool {
        !picker.saving
            && picker.job.is_none()
            && self.can_pick_cwd()
            && picker.key == self.key()
            && self.active_workspace_scope().as_ref() == Some(&picker.scope)
            && picker.directory.as_deref().is_some_and(|dir| {
                dir != picker.scope.cwd.as_ref() && dir == picker.field.read(cx).value().trim()
            })
    }

    fn submit_cwd(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.cwd_picker.as_ref().filter(|p| self.cwd_ready(p, cx)) else {
            return;
        };
        let Some(cwd) = picker.directory.clone() else {
            return;
        };
        if picker.scope.session.is_empty() {
            let key = picker.key.clone();
            self.workspace_mut()
                .draft_launch
                .entry(key)
                .or_default()
                .cwd = Some(cwd);
            self.persist(cx);
            self.close_cwd_picker(window, cx);
            self.cwd_changed(cx);
            return;
        }
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        let scope = picker.scope.clone();
        let picker = self.cwd_picker.as_mut().unwrap();
        picker.error = None;
        picker.saving = true;
        cx.notify();
        if !self.canonical {
            self.send_cwd(scope, cwd, None);
            return;
        }
        // The last resume revision may already be stale after a completed turn.
        let target = scope.clone();
        let cached = self
            .sessions
            .get(&scope.session)
            .and_then(|s| s.revision.map(|rev| (rev, s.generation)));
        let fetch = self.runtime.spawn(async move {
            match gateway
                .session_version(&target.session, &target.profile)
                .await
            {
                Ok(None) => Ok(cached),
                Err(error) if missing_rest_method(&error) => Ok(cached),
                version => version,
            }
        });
        let abort = fetch.abort_handle();
        let task = cx.spawn_in(window, async move |view, cx| {
            let version = fetch.await.context(tr("无法读取会话版本")).and_then(|v| v);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(picker) = this.cwd_picker.as_mut() else {
                    return;
                };
                picker.job = None;
                match version {
                    Ok(Some(version)) => this.send_cwd(scope, cwd, Some(version)),
                    Ok(None) => this.cwd_unsupported(window, cx),
                    Err(error) => this.cwd_failed(error.to_string()),
                }
                cx.notify();
            });
        });
        picker.job = Some(WorkspaceRequest { _task: task, abort });
    }

    fn send_cwd(&mut self, scope: WorkspaceScope, cwd: String, version: Option<(u64, u64)>) {
        if !self.can_pick_cwd() || self.active_workspace_scope().as_ref() != Some(&scope) {
            self.cwd_failed(tr("会话正在运行，请稍后重试").to_owned());
            return;
        }
        let (method, params) = change_request(
            &scope,
            &self.sessions[&scope.session].runtime,
            &cwd,
            version,
        );
        if !self.call(method, params, Call::ChangeCwd(scope)) {
            self.cwd_failed(tr("网关未连接").to_owned());
        }
    }

    pub(super) fn cwd_failed(&mut self, message: String) {
        if let Some(picker) = &mut self.cwd_picker {
            picker.saving = false;
            picker.error = Some(message);
        } else {
            self.banner = Some(message.into());
        }
    }

    fn cwd_unsupported(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cwd_unavailable = true;
        if let Some(picker) = &mut self.cwd_picker {
            picker.saving = false;
        }
        self.close_cwd_picker(window, cx);
        self.banner = Some(tr("当前网关不支持此操作").into());
    }

    pub(super) fn cwd_response(
        &mut self,
        scope: WorkspaceScope,
        result: &Value,
        error: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = error {
            if error["code"] == -32601 {
                self.cwd_unsupported(window, cx);
            } else if error["code"] == 4009 || error["data"]["reason"] == "session_busy" {
                self.cwd_failed(tr("会话正在运行，请稍后重试").to_owned());
            } else {
                self.cwd_failed(rpc_error(error));
            }
            return;
        }
        if !self
            .sessions
            .get_mut(&scope.session)
            .is_some_and(|s| apply_receipt(s, result))
        {
            self.cwd_failed(tr("未收到网关确认").to_owned());
            return;
        }
        if let Some(picker) = &mut self.cwd_picker {
            picker.saving = false;
        }
        self.close_cwd_picker(window, cx);
        if self.selected.as_ref() == Some(&scope.session) {
            self.cwd_changed(cx);
        }
        if self.projects.profile == scope.profile {
            self.refresh_project_tree();
        }
    }

    pub(super) fn cwd_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_files_scope(cx);
        self.refresh_review_scope(cx);
        self.references_changed(cx);
        cx.notify();
    }

    pub(super) fn cwd_picker_body(
        &self,
        picker: &Picker,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use gpui_component::{
            button::{Button, ButtonVariants},
            menu::{DropdownMenu, PopupMenuItem},
        };
        let path = picker.field.read(cx).value();
        let saving = picker.saving;
        let ready = self.cwd_ready(picker, cx);
        let desktop = cx.entity().downgrade();
        let projects = project_paths(&self.projects, &picker.scope.profile);
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .when(!projects.is_empty(), |bar| {
                bar.child(
                    Button::new("cwd-projects")
                        .ghost()
                        .compact()
                        .disabled(saving)
                        .label(tr("项目"))
                        .child(symbol(icons::CHEVRON_DOWN, 10.))
                        .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |menu, _, _| {
                            projects.iter().fold(menu, |menu, (name, path)| {
                                let desktop = desktop.clone();
                                let path = path.clone();
                                menu.item(PopupMenuItem::new(name.clone()).on_click(
                                    move |_, window, cx| {
                                        let path = path.clone();
                                        let desktop = desktop.clone();
                                        window.defer(cx, move |window, cx| {
                                            let _ = desktop.update(cx, |this, cx| {
                                                this.browse_cwd(path, window, cx)
                                            });
                                        });
                                    },
                                ))
                            })
                        }),
                )
            })
            .when_some(
                parent_folder(path.trim()).map(str::to_owned),
                |bar, parent| {
                    bar.child(
                        icon_button("cwd-parent", icons::ARROW_UP, tr("上一级目录")).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.browse_cwd(parent.clone(), window, cx)
                            }),
                        ),
                    )
                },
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(text_field(&picker.field).disabled(saving)),
            )
            .child(
                control("cwd-go", tr("前往"))
                    .on_click(cx.listener(|this, _, window, cx| this.browse_cwd_input(window, cx))),
            );
        let status = if saving {
            Some(tr("正在更改工作目录…"))
        } else if picker.job.is_some() {
            Some(tr("正在读取目录…"))
        } else if picker.folders.is_empty() && picker.error.is_none() {
            Some(tr("没有子文件夹"))
        } else {
            None
        };
        let entity = cx.entity();
        let rows = uniform_list("cwd-folders", picker.folders.len(), move |range, _, app| {
            range
                .filter_map(|index| {
                    let folder = entity
                        .read(app)
                        .cwd_picker
                        .as_ref()?
                        .folders
                        .get(index)?
                        .clone();
                    let desktop = entity.downgrade();
                    Some(
                        div()
                            .id(("cwd-folder", index))
                            .w_full()
                            .h(px(25.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(ink(INK))
                            .hover(|row| row.bg(rgb(0xeaf0f8)))
                            .child(symbol(icons::FOLDER, 14.))
                            .child(div().min_w_0().truncate().child(folder.name))
                            .on_click(move |_, window, cx| {
                                let _ = desktop.update(cx, |this, cx| {
                                    this.browse_cwd(folder.path.clone(), window, cx)
                                });
                            }),
                    )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&picker.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(bar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h((window.viewport_size().height - px(250.)).clamp(px(60.), px(260.)))
                    .children(status.map(|s| {
                        div()
                            .px_2()
                            .text_size(px(12.))
                            .text_color(ink(MUTED))
                            .child(s)
                    }))
                    .when(status.is_none(), |body| body.child(rows)),
            )
            .children(picker.error.clone().map(|error| {
                div()
                    .text_size(px(11.))
                    .text_color(ink(super::view::DANGER))
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(control("cancel-cwd", tr("取消")).on_click(
                        cx.listener(|this, _, window, cx| this.close_cwd_picker(window, cx)),
                    ))
                    .child(
                        primary("apply-cwd", tr("使用此文件夹"), ready).on_click(
                            cx.listener(|this, _, window, cx| this.submit_cwd(window, cx)),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_navigation_stays_on_the_gateway_volume() {
        for (path, parent) in [
            ("/", None),
            ("/home/", Some("/")),
            ("/work/my project", Some("/work")),
            ("~/project", Some("~/")),
            ("~/", None),
            (r"C:\", None),
            (r"C:\work", Some(r"C:\")),
            ("D:/repo/src/", Some("D:/repo")),
            (r"\\server\share\repo", Some(r"\\server\share")),
            (r"\\server\share", None),
        ] {
            assert_eq!(parent_folder(path), parent, "{path}");
        }
    }

    #[test]
    fn project_shortcuts_are_profile_scoped_and_skip_archived_and_folderless_projects() {
        let mut projects = Projects::default();
        projects.profile = "work".into();
        projects.items = serde_json::from_value(json!([
            {"id":"p", "name":"Code", "primary_path":"/src",
                "folders":[{"path":"/src","is_primary":true},{"path":"/docs"}]},
            {"id":"q", "name":"Other", "archived":true, "primary_path":"/other"},
            {"id":"empty", "name":"Inbox"}
        ]))
        .unwrap();
        assert!(project_paths(&projects, "home").is_empty());
        let choices = project_paths(&projects, "work");
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].0, "Code");
        assert_eq!(choices[0].1, "/src");
        assert_eq!(choices[1].1, "/docs");
    }

    #[test]
    fn requests_target_live_or_versioned_sessions_without_touching_membership() {
        let scope = WorkspaceScope {
            session: "stored".into(),
            profile: "work".into(),
            cwd: "/old".into(),
        };
        let (method, params) = change_request(&scope, "live", "/new", None);
        assert_eq!(method, "session.cwd.set");
        assert_eq!(
            params,
            json!({"session_id":"live","profile":"work","cwd":"/new"})
        );

        let (method, mut params) = change_request(&scope, "live", "/new", Some((8, 4)));
        assert_eq!(method, "session.mutate");
        let request_id = params
            .as_object_mut()
            .unwrap()
            .remove("request_id")
            .unwrap();
        assert!(uuid::Uuid::parse_str(request_id.as_str().unwrap()).is_ok());
        assert_eq!(
            params,
            json!({
                "session_id":"stored","profile":"work","operation":"workspace",
                "expected_revision":8,"expected_generation":4,"payload":{"cwd":"/new"}
            })
        );
    }

    #[test]
    fn receipt_adopts_normalized_directory_and_drops_old_branch() {
        let mut session = Session::default();
        session.branch = "main".into();
        assert!(apply_receipt(
            &mut session,
            &json!({
                "cwd":"/normalized","branch":null,"revision":10,"execution_generation":3
            })
        ));
        assert_eq!(session.generation, 3);
        assert_eq!(session.revision, Some(10));
        assert!(session.branch.is_empty());
        assert!(!apply_receipt(&mut session, &json!({"revision":11})));
        assert!(!apply_receipt(
            &mut session,
            &json!({"cwd":"/old","execution_generation":2})
        ));
        assert!(!apply_receipt(
            &mut session,
            &json!({"cwd":"/old","revision":9})
        ));
        assert_eq!(session.cwd.as_ref(), "/normalized");
        assert_eq!(session.revision, Some(10));
    }
}
