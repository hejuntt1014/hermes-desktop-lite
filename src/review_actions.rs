use gpui::{
    Context, Div, Entity, EntityInputHandler, Focusable, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, TextareaState};

use super::{
    ChangedFile, Desktop, Diff, Mode, Review, WorkspaceRequest,
    api::{self, Action, PullRequest, Repo},
    diff_lines, parse_diff,
};
use crate::{
    app::view::{DANGER, control, primary, text_area},
    gateway::missing_rest_method,
    i18n::{format_text, text as tr},
    style::MUTED,
    theme::{ink, rgb},
};

#[derive(Default)]
pub(super) struct Tools {
    routes: Option<api::Routes>,
    pub(super) branch: Option<String>,
    pr: Option<PullRequest>,
    context: Option<api::CommitContext>,
    input: Option<(Entity<TextareaState>, Subscription)>,
    preview: Option<Diff>,
    scroll: UniformListScrollHandle,
    pub(super) confirm: Option<Action>,
    notice: Option<(SharedString, bool)>,
    info_job: Option<WorkspaceRequest>,
    pr_job: Option<WorkspaceRequest>,
    context_job: Option<WorkspaceRequest>,
    write: Option<Task<()>>,
}

impl Tools {
    pub(super) fn busy(&self) -> bool {
        self.write.is_some()
    }

    pub(super) fn reset_view(&mut self) {
        self.info_job = None;
        self.pr_job = None;
        self.context_job = None;
        self.preview = None;
        self.context = None;
        self.confirm = None;
        self.notice = None;
    }

    pub(super) fn refresh(&mut self) {
        self.reset_view();
        self.routes = None;
        self.branch = None;
        self.pr = None;
    }

    fn supports(&self, route: &str) -> bool {
        self.routes
            .as_ref()
            .is_some_and(|routes| routes.contains(route))
    }
}

impl Review {
    fn actionable(&self) -> bool {
        self.open
            && self.mode == Mode::Working
            && self.root.is_some()
            && self.list_job.is_none()
            && self.list_error.is_none()
            && !self.tools.busy()
    }
}

impl Desktop {
    fn review_repo(&self) -> Option<Repo> {
        let scope = self.review.target.clone()?;
        if !self.review.actionable() || self.active_workspace_scope().as_ref() != Some(&scope) {
            return None;
        }
        Some(Repo::new(
            self.gateway.clone()?,
            scope,
            self.review.root.clone()?,
        ))
    }

    fn review_read<T: Send + 'static>(
        &self,
        request: impl Future<Output = T> + Send + 'static,
        complete: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> WorkspaceRequest {
        let fetch = self.runtime.spawn(request);
        let abort = fetch.abort_handle();
        let task = cx.spawn(async move |view, cx| {
            if let Ok(result) = fetch.await {
                let _ = view.update(cx, |this, cx| {
                    complete(this, result, cx);
                    cx.notify();
                });
            }
        });
        WorkspaceRequest { _task: task, abort }
    }

    pub(super) fn load_review_tools(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.review_repo() else {
            return;
        };
        let cached = self.review.tools.routes.clone();
        self.review.tools.info_job = Some(self.review_read(
            async move {
                let routes = async {
                    match cached {
                        Some(routes) => routes,
                        None => repo.routes().await,
                    }
                };
                let (routes, branch) = tokio::join!(routes, repo.branch());
                (routes, branch, repo)
            },
            |this, (routes, branch, repo), cx| {
                let tools = &mut this.review.tools;
                tools.info_job = None;
                if tools.branch != branch {
                    tools.pr = None;
                }
                tools.routes = Some(routes);
                tools.branch = branch;
                this.load_review_details(repo, cx);
            },
            cx,
        ));
    }

    // Large diffs and GitHub lookups should not block staging or each other.
    fn load_review_details(&mut self, repo: Repo, cx: &mut Context<Self>) {
        if !self.review.files.is_empty() && self.review.tools.supports(api::COMMIT) {
            let repo = repo.clone();
            self.review.tools.context_job = Some(self.review_read(
                async move { repo.context().await.ok() },
                |this, context, _| {
                    this.review.tools.context_job = None;
                    this.review.tools.context = context;
                },
                cx,
            ));
        }
        if let Some(branch) = self.review.tools.branch.clone()
            && self.review.tools.pr.is_none()
        {
            self.review.tools.pr_job = Some(self.review_read(
                async move { repo.pull_request(&branch).await },
                |this, pr, _| {
                    this.review.tools.pr_job = None;
                    this.review.tools.pr = pr;
                },
                cx,
            ));
        }
    }

    fn run_review_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(repo) = self.review_repo() else {
            return;
        };
        let route = action.route();
        let tools = &mut self.review.tools;
        if !tools.supports(route) || tools.info_job.is_some() {
            return;
        }
        let preview = tools.context.take();
        let branch = tools.branch.clone();
        let files = if matches!(action, Action::Revert(_) | Action::Commit(_)) {
            self.review.files.clone()
        } else {
            Vec::new()
        };
        tools.notice = None;
        tools.confirm = None;
        let request = self
            .runtime
            .spawn(async move { repo.run(action, preview, files, branch).await });
        let task = cx.spawn(async move |view, cx| {
            let result = request
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!(tr("Git 操作失败"))));
            let _ = view.update(cx, |this, cx| {
                let tools = &mut this.review.tools;
                tools.write = None;
                if matches!(route, api::PUSH | api::CREATE | api::COMMIT) {
                    tools.pr = None;
                }
                let notice = match result {
                    Ok(api::Reply::Created(url)) => {
                        if this.review.open {
                            cx.open_url(&url);
                        }
                        Some((tr("已创建拉取请求").into(), false))
                    }
                    Ok(api::Reply::Done) if route == api::COMMIT => {
                        tools.input = None;
                        Some((tr("已提交变更").into(), false))
                    }
                    Ok(api::Reply::Done) if route == api::PUSH => {
                        Some((tr("已推送分支").into(), false))
                    }
                    Ok(api::Reply::Done) => None,
                    Err(error) => {
                        if missing_rest_method(&error)
                            && let Some(routes) = &mut tools.routes
                        {
                            routes.remove(route);
                        }
                        Some((error.to_string().into(), true))
                    }
                };
                // Even a failed request can have staged files or pushed the branch.
                this.load_review(cx);
                this.review.tools.notice = notice;
                cx.notify();
            });
        });
        tools.write = Some(task);
        cx.notify();
    }

    fn review_action_button(
        &self,
        id: &'static str,
        label: &'static str,
        action: Action,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        control(id, label)
            .when(matches!(action, Action::Revert(_)), |button| {
                button.text_color(ink(DANGER))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if matches!(action, Action::Stage(_) | Action::Unstage(_)) {
                    this.run_review_action(action.clone(), cx);
                } else {
                    this.review.tools.confirm = Some(action.clone());
                    this.review.tools.notice = None;
                    cx.notify();
                }
            }))
    }

    pub(super) fn review_file_actions(
        &self,
        mut row: Div,
        file: &ChangedFile,
        cx: &mut Context<Self>,
    ) -> Div {
        let tools = &self.review.tools;
        if !self.review.actionable()
            || tools.info_job.is_some()
            || tools.confirm.is_some()
            || !api::valid_file(&file.path)
        {
            return row;
        }
        let path = Some(file.path.clone());
        if file.staged && tools.supports(api::UNSTAGE) {
            row = row.child(self.review_action_button(
                "unstage-file",
                tr("取消暂存"),
                Action::Unstage(path.clone()),
                cx,
            ));
        } else if !file.staged && tools.supports(api::STAGE) {
            row = row.child(self.review_action_button(
                "stage-file",
                tr("暂存"),
                Action::Stage(path.clone()),
                cx,
            ));
        }
        if tools.supports(api::REVERT) {
            row = row.child(self.review_action_button(
                "revert-file",
                tr("还原…"),
                Action::Revert(path),
                cx,
            ));
        }
        row
    }

    pub(super) fn review_toolbar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let review = &self.review;
        let tools = &review.tools;
        if review.mode != Mode::Working {
            return None;
        }
        let mut bar = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .border_t_1()
            .border_color(rgb(0xe8edf4))
            .px_2()
            .py_1();
        if tools.busy() {
            return Some(bar.child(note(tr("正在执行 Git 操作…"), false)));
        }
        if let Some((message, error)) = &tools.notice {
            bar = bar.child(note(message.clone(), *error));
        }
        if !review.actionable() || tools.info_job.is_some() {
            return tools.notice.is_some().then_some(bar);
        }
        if let Some(action) = &tools.confirm {
            let branch = tools.branch.as_deref().unwrap_or_default();
            let (warning, submit) = match action {
                Action::Revert(Some(path)) => (
                    format_text!(
                        "还原“{}”的全部变更？未跟踪的文件和文件夹会被删除，此操作无法撤销。",
                        "Discard all changes to “{}”? Untracked files and folders will be deleted. This cannot be undone.",
                        path
                    ),
                    tr("确认还原"),
                ),
                Action::Revert(None) => (
                    tr("还原整个仓库的全部变更？未跟踪的文件和文件夹会被删除，此操作无法撤销。")
                        .to_owned(),
                    tr("确认全部还原"),
                ),
                Action::Push => (
                    format_text!(
                        "将分支“{branch}”推送到远程仓库？",
                        "Push branch “{branch}” to the remote?"
                    ),
                    tr("推送"),
                ),
                Action::Create => (
                    format_text!(
                        "推送分支“{branch}”并使用提交记录创建拉取请求？",
                        "Push “{branch}” and create a pull request from its commits?"
                    ),
                    tr("创建拉取请求"),
                ),
                _ => return None,
            };
            let action = action.clone();
            return Some(
                bar.child(note(warning, matches!(action, Action::Revert(_))))
                    .child(
                        line()
                            .justify_end()
                            .child(self.cancel_review_action(cx))
                            .child(primary("confirm-git", submit, true).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.run_review_action(action.clone(), cx);
                                },
                            ))),
                    ),
            );
        }

        let mut changes = Vec::new();
        let files = &review.files;
        if !files.is_empty() && tools.supports(api::STAGE) {
            changes.push(self.review_action_button(
                "stage-all",
                tr("全部暂存"),
                Action::Stage(None),
                cx,
            ));
        }
        if files.iter().any(|f| f.staged) && tools.supports(api::UNSTAGE) {
            changes.push(self.review_action_button(
                "unstage-all",
                tr("全部取消暂存"),
                Action::Unstage(None),
                cx,
            ));
        }
        if !files.is_empty() && tools.supports(api::REVERT) {
            changes.push(self.review_action_button(
                "revert-all",
                tr("全部还原…"),
                Action::Revert(None),
                cx,
            ));
        }
        let mut actions = Vec::new();
        if tools.context.is_some() {
            actions.push(
                primary("preview-commit", tr("提交变更…"), true)
                    .on_click(cx.listener(|this, _, window, cx| this.preview_commit(window, cx))),
            );
        }
        if tools.branch.is_some() && tools.supports(api::PUSH) {
            actions.push(self.review_action_button("push", tr("推送"), Action::Push, cx));
        }
        match &tools.pr {
            Some(PullRequest::Open { url, number, state }) => {
                let label = match state.as_str() {
                    "merged" => {
                        format_text!("打开 PR #{number}（已合并）", "Open PR #{number} (merged)")
                    }
                    "closed" => {
                        format_text!("打开 PR #{number}（已关闭）", "Open PR #{number} (closed)")
                    }
                    _ => format_text!("打开 PR #{number}", "Open PR #{number}"),
                };
                let url = url.clone();
                actions.push(control("open-pr", label).on_click(move |_, _, cx| cx.open_url(&url)));
            }
            Some(PullRequest::Create) if tools.supports(api::CREATE) => {
                actions.push(self.review_action_button(
                    "create-pr",
                    tr("创建拉取请求"),
                    Action::Create,
                    cx,
                ));
            }
            _ => {}
        }
        if changes.is_empty() && actions.is_empty() {
            return tools.notice.is_some().then_some(bar);
        }
        Some(
            bar.child(
                line()
                    .flex_wrap()
                    .children(changes)
                    .child(div().flex_1())
                    .children(actions),
            ),
        )
    }

    fn cancel_review_action(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        control("cancel-git", tr("取消")).on_click(cx.listener(|this, _, window, cx| {
            this.review.tools.preview = None;
            this.review.tools.confirm = None;
            this.review.focus.focus(window, cx);
            cx.notify();
        }))
    }

    fn preview_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tools = &mut self.review.tools;
        let Some(context) = &tools.context else {
            return;
        };
        let mut raw = tr("提交预览").to_owned();
        if let Some(branch) = &tools.branch {
            raw.push_str(" · ");
            raw.push_str(branch);
        }
        raw.push('\n');
        if context.diff.trim().is_empty() {
            let staged = self.review.files.iter().any(|file| file.staged);
            for file in self
                .review
                .files
                .iter()
                .filter(|file| !staged || file.staged)
            {
                raw.push_str(&file.path);
                raw.push('\n');
            }
        } else {
            raw.push_str(&context.diff);
        }
        if !context.recent.is_empty() {
            raw.push_str(&format_text!(
                "\n\n最近的提交\n{}",
                "\n\nRecent commits\n{}",
                context.recent
            ));
        }
        tools.preview = Some(parse_diff(&raw));
        tools.scroll = Default::default();
        tools.notice = None;
        let (input, _) = tools.input.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 5)
                    .placeholder(tr("请输入提交说明"))
            });
            let watch = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            (input, watch)
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn commit_form(&self, cx: &mut Context<Self>) -> Option<Div> {
        let tools = &self.review.tools;
        let preview = tools.preview.as_ref()?;
        let (input, _) = tools.input.as_ref()?;
        let enabled = !tools.busy() && !input.read(cx).value().trim().is_empty();
        let scope = if self.review.files.iter().any(|file| file.staged) {
            tr("仅提交已暂存的变更，不包含未跟踪的文件。")
        } else {
            tr("没有已暂存的变更，将暂存并提交所有变更，包括未跟踪的文件。")
        };
        let label = if tools.busy() {
            tr("正在提交变更…")
        } else {
            tr("提交变更")
        };
        let submit = primary("commit", label, enabled).when(enabled, |button| {
            button.on_click(cx.listener(|this, _, window, cx| {
                let Some((input, _)) = &this.review.tools.input else {
                    return;
                };
                if let Some(message) = input.update(cx, |input, cx| {
                    input
                        .marked_text_range(window, cx)
                        .is_none()
                        .then(|| input.value().to_string())
                }) && !message.trim().is_empty()
                {
                    this.run_review_action(Action::Commit(message), cx);
                }
            }))
        });
        let form = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(rgb(0xe8edf4))
            .child(note(scope, false))
            .child(text_area(input).disabled(tools.busy()))
            .child(
                line()
                    .justify_end()
                    .when(!tools.busy(), |row| {
                        row.child(self.cancel_review_action(cx))
                    })
                    .child(submit),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(diff_lines(preview, &tools.scroll, tr("仅显示部分提交预览")))
                .child(form),
        )
    }
}

fn line() -> Div {
    div().flex().items_center().gap_1().w_full()
}

fn note(label: impl Into<SharedString>, error: bool) -> Div {
    div()
        .text_size(px(12.))
        .text_color(ink(if error { DANGER } else { MUTED }))
        .child(label.into())
}
