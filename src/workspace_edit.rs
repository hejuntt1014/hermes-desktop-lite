use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, ClipboardItem, Context, Div, Entity, EntityInputHandler, SharedString, Subscription, Task,
    Window, div, prelude::*, px, relative,
};
use gpui_component::input::{Editor, EditorState, InputEvent, InputState};
use serde_json::{Value, json};

use super::{
    ChatImage, Desktop, FileEntry, FilePreview, WorkspaceRequest, file_api, path_name, string,
};
use crate::{
    app::{
        attachment_cache::Source,
        view::{DANGER, control, primary},
    },
    gateway::{WRITE_TEXT, missing_rest_method},
    i18n::{format_text, text as tr},
    style::MUTED,
    theme::{ink, rgb},
};

// Keep the path passed to read-text. The returned path can be a host-side
// sandbox translation, useful to detect a changed target but never for writing.
#[derive(Clone)]
pub(super) struct TextTarget {
    path: String,
    resolved: String,
    language: String,
}

impl TextTarget {
    pub(super) fn from_read(path: &str, value: &Value) -> Option<Self> {
        let text = value["text"].as_str()?;
        if value["binary"] != false
            || value["truncated"] != false
            || value["byteSize"].as_u64() != Some(text.len() as u64)
            || text.contains('\0')
            || path.is_empty()
            || string(value, "path").is_empty()
        {
            return None;
        }
        Some(Self {
            path: path.to_owned(),
            resolved: string(value, "path").to_owned(),
            language: string(value, "language").to_owned(),
        })
    }

    fn unchanged(&self, value: &Value, original: &str) -> bool {
        Self::from_read(&self.path, value).is_some_and(|target| target.resolved == self.resolved)
            && value["text"].as_str() == Some(original)
    }
}

pub(super) enum Leave {
    Cancel,
    Close,
    Folder(Vec<String>),
    Tab(bool),
    Preview(FileEntry, Option<String>, Option<ChatImage>),
}

struct Draft {
    field: Entity<EditorState>,
    _changes: Subscription,
    original: SharedString,
    target: TextTarget,
    error: Option<SharedString>,
    leave: Option<Leave>,
}

impl Draft {
    fn dirty(&self, cx: &App) -> bool {
        self.field.read(cx).value() != self.original
    }
}

pub(super) struct Rename {
    pub entry: FileEntry,
    pub field: Entity<InputState>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Tools {
    pub can_write: bool,
    pub can_rename: bool,
    write_probe: Option<WorkspaceRequest>,
    rename_probe: Option<WorkspaceRequest>,
    write: Option<Task<()>>,
    draft: Option<Draft>,
    pub rename: Option<Rename>,
}

impl Tools {
    pub(super) fn busy(&self) -> bool {
        self.write.is_some()
    }

    pub(super) fn editing(&self) -> bool {
        self.draft.is_some()
    }
}

impl Desktop {
    pub(super) fn probe_file_tools(&mut self, cx: &mut Context<Self>) {
        let (Some(gateway), Some(scope)) = (self.gateway.clone(), self.files.scope.clone()) else {
            return;
        };
        self.files.tools.can_write = false;
        self.files.tools.can_rename = false;
        let write_scope = scope.clone();
        let write_gateway = gateway.clone();
        let fetch = self.runtime.spawn(async move {
            write_scope
                .advertises_post(&write_gateway, WRITE_TEXT)
                .await
                .unwrap_or(false)
        });
        let abort = fetch.abort_handle();
        let task = cx.spawn(async move |view, cx| {
            let supported = fetch.await.unwrap_or(false);
            let _ = view.update(cx, |this, cx| {
                this.files.tools.can_write = supported;
                cx.notify();
            });
        });
        self.files.tools.write_probe = Some(WorkspaceRequest { _task: task, abort });

        // SSH capability discovery may still be running. Keep rename hidden
        // until status explicitly confirms support for this profile.
        let fetch = self.runtime.spawn(async move {
            let mut seconds = 1;
            loop {
                let Ok(status) = scope.get(&gateway, "api/status", vec![], false).await else {
                    return false;
                };
                if status["fs_rename"] == true || status["fs_rename_pending"] != true {
                    return status["fs_rename"] == true;
                }
                tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                seconds = (seconds * 2).min(10);
            }
        });
        let abort = fetch.abort_handle();
        let task = cx.spawn(async move |view, cx| {
            let supported = fetch.await.unwrap_or(false);
            let _ = view.update(cx, |this, cx| {
                this.files.tools.can_rename = supported;
                cx.notify();
            });
        });
        self.files.tools.rename_probe = Some(WorkspaceRequest { _task: task, abort });
    }

    pub(super) fn begin_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(FilePreview::Text {
            content,
            shortened: false,
            target: Some(target),
            ..
        }) = &self.files.visible.preview
        else {
            return;
        };
        let tools = &mut self.files.tools;
        if !tools.can_write || tools.busy() || tools.editing() || tools.rename.is_some() {
            return;
        }
        let field = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(target.language.clone())
                .line_number(true)
                .default_value(content.clone())
        });
        let changes = cx.subscribe(&field, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut this.files.tools.draft
            {
                draft.leave = None;
                cx.notify();
            }
        });
        field.update(cx, |field, cx| field.focus(window, cx));
        tools.draft = Some(Draft {
            field,
            _changes: changes,
            original: content.clone(),
            target: target.clone(),
            error: None,
            leave: None,
        });
        cx.notify();
    }

    // All navigation that could replace the preview comes through here. Keep
    // the editor mounted until the user saves, discards, or undoes their edits.
    pub(super) fn defer_file_navigation(&mut self, leave: Leave, cx: &mut Context<Self>) -> bool {
        let tools = &mut self.files.tools;
        if tools.busy() {
            return true;
        }
        if let Some(draft) = &mut tools.draft
            && draft.dirty(cx)
        {
            draft.leave = Some(leave);
            cx.notify();
            return true;
        }
        tools.draft = None;
        if tools.rename.take().is_some() {
            self.files.error = None;
        }
        false
    }

    pub(in crate::app) fn protect_file_edits(&mut self, cx: &mut Context<Self>) -> bool {
        self.defer_file_navigation(Leave::Cancel, cx)
    }

    pub(in crate::app) fn escape_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.tools.busy() {
            return;
        }
        if self.files.tools.rename.is_some() {
            self.cancel_file_rename(window, cx);
        } else if self.files.tools.editing() {
            self.cancel_file_edit(window, cx);
        } else {
            self.close_files(window, cx);
        }
    }

    fn cancel_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.files.tools.draft
            && draft.leave.take().is_some()
        {
            draft.field.update(cx, |field, cx| field.focus(window, cx));
            cx.notify();
        } else if !self.protect_file_edits(cx) {
            self.files.focus.focus(window, cx);
            self.refresh_files_scope(cx);
            self.reload_invalidated_preview(cx);
            cx.notify();
        }
    }

    fn finish_file_edit(&mut self, saved: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.tools.busy() {
            return;
        }
        let Some(draft) = self.files.tools.draft.take() else {
            return;
        };
        self.files.focus.focus(window, cx);
        let next = draft.leave.unwrap_or(Leave::Cancel);
        if self.active_workspace_scope() != self.files.scope {
            self.refresh_files_scope(cx);
        } else {
            match next {
                Leave::Close => {
                    self.close_files(window, cx);
                }
                Leave::Folder(trail) => self.read_folder(trail, cx),
                Leave::Tab(collection) => {
                    if saved || draft.error.is_some() {
                        self.files.visible.preview = None;
                    }
                    self.set_file_tab(collection, cx);
                }
                Leave::Preview(entry, fragment, image) => {
                    self.preview_file(entry, fragment, image, cx)
                }
                Leave::Cancel => {
                    if (saved || draft.error.is_some() || self.files.visible.preview.is_none())
                        && let Some(entry) = self.files.visible.selected.clone()
                    {
                        self.preview_file(entry, None, None, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn save_file_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        let Some(scope) = self.files.scope.clone() else {
            return;
        };
        let current = self.active_workspace_scope();
        let tools = &mut self.files.tools;
        if tools.busy() || !tools.can_write {
            return;
        }
        let Some(draft) = &mut tools.draft else {
            return;
        };
        if current.as_ref() != Some(&scope) {
            draft.error = Some(tr("工作区已切换，请先复制草稿").into());
            cx.notify();
            return;
        }
        let Some(content) = draft.field.update(cx, |field, cx| {
            field
                .marked_text_range(window, cx)
                .is_none()
                .then(|| field.value())
        }) else {
            return;
        };
        if content == draft.original {
            return;
        }
        draft.error = None;
        let original = draft.original.clone();
        let target = draft.target.clone();
        let key = scope.session.clone();
        let source = Source::File(target.path.clone().into());
        let submitted = content.clone();
        let request = self.runtime.spawn(async move {
            let latest = file_api(
                &gateway,
                &scope,
                "api/fs/read-text",
                Some(&target.path),
                true,
            )
            .await?;
            ensure!(
                target.unchanged(&latest, &original),
                tr("远端文件已更改。请复制草稿，再重新载入文件。")
            );
            gateway
                .write_session_text(&target.path, &content, &scope.profile, &scope.session)
                .await
        });
        tools.write = Some(cx.spawn_in(window, async move |view, cx| {
            let result = request
                .await
                .context(tr("保存文件失败"))
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                this.files.tools.write = None;
                match result {
                    Ok(()) => {
                        this.refresh_received_attachments(&key, &[source]);
                        if this.files.hidden.selected.as_ref().map(|e| &e.path)
                            == this.files.visible.selected.as_ref().map(|e| &e.path)
                        {
                            this.files.hidden.preview_job = None;
                            this.files.hidden.preview = None;
                        }
                        // A queued edit can arrive before the read-only state renders.
                        if let Some(draft) = &mut this.files.tools.draft
                            && draft.field.read(cx).value() != submitted
                        {
                            draft.original = submitted;
                            draft.leave = None;
                            this.files.visible.preview = None;
                            cx.notify();
                            return;
                        }
                        this.finish_file_edit(true, window, cx);
                    }
                    Err(error) => {
                        if missing_rest_method(&error) {
                            this.files.tools.can_write = false;
                        }
                        if let Some(draft) = &mut this.files.tools.draft {
                            draft.error = Some(
                                format_text!("保存失败 · {error}", "Save failed · {error}").into(),
                            );
                            draft.leave = None;
                        }
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn file_editor(&self, toolbar: Div, cx: &mut Context<Self>) -> Div {
        let tools = &self.files.tools;
        let draft = tools.draft.as_ref().unwrap();
        let dirty = draft.dirty(cx);
        let confirm = draft.leave.is_some();
        let enabled = dirty && !tools.busy() && tools.can_write;
        let field = draft.field.clone();
        let copy = super::icon_button("copy-file-draft", crate::icons::COPY, tr("复制草稿"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    field.read(cx).value().to_string(),
                ));
            });
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .p_2()
            .border_t_1()
            .border_color(rgb(0xe5eaf2))
            .text_size(px(12.))
            .text_color(ink(MUTED))
            .child(div().flex_1().min_w_0().child(if tools.busy() {
                tr("正在保存…")
            } else if confirm {
                tr("要保存文件更改吗？")
            } else if dirty {
                tr("有未保存的编辑")
            } else {
                ""
            }))
            .when(!tools.busy(), |row| {
                row.child(
                    control(
                        "cancel-file-edit",
                        if confirm {
                            tr("继续编辑")
                        } else {
                            tr("取消")
                        },
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_file_edit(window, cx))),
                )
            })
            .when(confirm && !tools.busy(), |row| {
                row.child(
                    control("discard-file-edit", tr("放弃更改"))
                        .text_color(ink(DANGER))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.finish_file_edit(false, window, cx)
                        })),
                )
            })
            .when(tools.can_write, |row| {
                row.child(
                    primary("save-file-edit", tr("保存"), enabled).when(enabled, |button| {
                        button.on_click(
                            cx.listener(|this, _, window, cx| this.save_file_edit(window, cx)),
                        )
                    }),
                )
            });
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(toolbar.child(copy))
            .child(
                div().flex_1().min_h_0().overflow_hidden().child(
                    Editor::new(&draft.field)
                        .w_full()
                        .h(relative(1.))
                        .appearance(false)
                        .font_family(crate::theme::code_family())
                        .text_size(px(12.))
                        .readonly(tools.busy()),
                ),
            )
            .children(draft.error.clone().map(|error| {
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(12.))
                    .text_color(ink(DANGER))
                    .child(error)
            }))
            .child(footer)
    }
}

fn rename_body(path: &str, name: &str) -> Result<Value> {
    let name = name.trim();
    ensure!(
        !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0']),
        tr("请输入有效的名称，不能包含路径")
    );
    Ok(json!({"path": path, "name": name}))
}

pub(in crate::app) fn renamed_path(path: &str, old: &str, new: &str) -> Option<String> {
    let suffix = path.strip_prefix(old)?;
    (suffix.is_empty() || suffix.starts_with(['/', '\\'])).then(|| format!("{new}{suffix}"))
}

impl Desktop {
    pub(super) fn start_file_rename(
        &mut self,
        entry: FileEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.files.tools.can_rename
            || self.files.tools.busy()
            || self.files.tools.editing()
            || self.files.collection.open
            || self.files.directory_job.is_some()
            || !self.files.entries.iter().any(|e| e.path == entry.path)
        {
            return;
        }
        let field = cx.new(|cx| InputState::new(window, cx).default_value(entry.name.clone()));
        let events = cx.subscribe_in(&field, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_file_rename(window, cx);
            }
        });
        field.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        self.files.error = None;
        self.files.tools.rename = Some(Rename {
            entry,
            field,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn cancel_file_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.files.tools.busy() {
            self.files.tools.rename = None;
            self.files.error = None;
            self.files.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn submit_file_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(gateway), Some(scope)) = (self.gateway.clone(), self.files.scope.clone()) else {
            return;
        };
        if !self.files.tools.can_rename
            || self.files.tools.busy()
            || self.active_workspace_scope().as_ref() != Some(&scope)
        {
            return;
        }
        let Some(rename) = &self.files.tools.rename else {
            return;
        };
        let Some(name) = rename.field.update(cx, |field, cx| {
            field
                .marked_text_range(window, cx)
                .is_none()
                .then(|| field.value())
        }) else {
            return;
        };
        if name.trim() == rename.entry.name {
            self.cancel_file_rename(window, cx);
            return;
        }
        if self
            .files
            .entries
            .iter()
            .any(|other| other.name == name.trim())
        {
            self.files.error = Some(tr("已存在同名文件或文件夹").into());
            cx.notify();
            return;
        }
        let old = rename.entry.path.clone();
        let body = match rename_body(&old, &name) {
            Ok(body) => body,
            Err(error) => {
                self.files.error = Some(error.to_string().into());
                cx.notify();
                return;
            }
        };
        self.files.error = None;
        let request = self.runtime.spawn(async move {
            let reply = gateway
                .api(
                    reqwest::Method::POST,
                    "api/fs/rename",
                    &scope.profile_query(),
                    Some(body),
                )
                .await?;
            let path = string(&reply, "path");
            ensure!(
                reply["ok"] == true && !path.is_empty(),
                tr("未收到网关确认")
            );
            Ok::<_, anyhow::Error>(path.to_owned())
        });
        self.files.tools.write = Some(cx.spawn_in(window, async move |view, cx| {
            let result = request
                .await
                .context(tr("重命名失败"))
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                this.files.tools.write = None;
                match result {
                    Ok(new) => {
                        this.cancel_file_rename(window, cx);
                        this.apply_file_rename(&old, &new, cx);
                    }
                    Err(error) => {
                        if missing_rest_method(&error) {
                            this.files.tools.can_rename = false;
                            this.cancel_file_rename(window, cx);
                        }
                        this.files.error = Some(
                            format_text!("重命名失败 · {error}", "Rename failed · {error}").into(),
                        );
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_file_rename(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        if let Some(scope) = self.files.scope.clone() {
            self.refresh_received_attachments(
                &scope.session,
                &[
                    Source::File(old.to_owned().into()),
                    Source::File(new.to_owned().into()),
                ],
            );
        }
        if let Some(entry) = self
            .files
            .entries
            .iter_mut()
            .find(|entry| entry.path == old)
        {
            entry.path = new.to_owned();
            entry.name = path_name(new).to_owned();
        }
        self.files
            .entries
            .sort_by_cached_key(|entry| (!entry.is_directory, entry.name.to_lowercase()));
        self.files.collection.rename_path(old, new);
        for tab in [&mut self.files.visible, &mut self.files.hidden] {
            if let Some(entry) = &mut tab.selected
                && let Some(path) = renamed_path(&entry.path, old, new)
            {
                entry.name = path_name(&path).to_owned();
                entry.path = path;
                tab.selected_image = None;
                tab.preview_job = None;
                tab.preview = None;
            }
        }
        self.refresh_files_scope(cx);
        self.reload_invalidated_preview(cx);
    }

    pub(super) fn reload_invalidated_preview(&mut self, cx: &mut Context<Self>) {
        let tab = &self.files.visible;
        if tab.preview.is_none()
            && let Some(entry) = tab.selected.clone()
        {
            self.preview_file(entry, None, tab.selected_image.clone(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_is_a_single_basename() {
        assert_eq!(
            rename_body("/dir/item", " 新名.md ").unwrap(),
            json!({"path":"/dir/item", "name":"新名.md"})
        );
        for name in [" ", ".", " .. ", "a/b", "a\\b", "a\0b"] {
            assert!(rename_body("/dir/item", name).is_err());
        }
    }

    #[test]
    fn retargets_only_whole_path_segments() {
        assert_eq!(renamed_path("/a", "/a", "/b").as_deref(), Some("/b"));
        assert_eq!(renamed_path("/a/c", "/a", "/b").as_deref(), Some("/b/c"));
        assert_eq!(
            renamed_path(r"C:\a\c", r"C:\a", r"C:\b").as_deref(),
            Some(r"C:\b\c")
        );
        assert!(renamed_path("/aa/c", "/a", "/b").is_none());
    }

    #[test]
    fn requires_a_lossless_read_and_an_unchanged_target() {
        let original = json!({"path":"/host/note", "text":"你", "byteSize":3, "binary":false, "truncated":false});
        let target = TextTarget::from_read("/workspace/note", &original).unwrap();
        assert_eq!(target.path, "/workspace/note");
        assert!(target.unchanged(&original, "你"));
        assert!(!target.unchanged(&original, "他"));
        for (key, value) in [
            ("binary", json!(true)),
            ("truncated", json!(true)),
            ("path", json!("/other/note")),
            ("byteSize", json!(1)),
            ("text", json!("他")),
        ] {
            let mut changed = original.clone();
            changed[key] = value;
            assert!(!target.unchanged(&changed, "你"));
        }
    }
}
