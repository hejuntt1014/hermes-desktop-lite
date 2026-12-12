use std::collections::HashSet;

use gpui::{
    Context, Div, Entity, FocusHandle, ScrollHandle, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Call, Desktop, rpc_error,
    settings_view::segments,
    view::{DANGER, SELECTED, control, icon_button, primary, text_field},
};
use crate::{
    i18n::{format_text, text as tr},
    icons,
    session::{Summary, compact_preview},
    style::{ACCENT, INK, MUTED},
    theme::{ink, rgb},
};

#[derive(Deserialize)]
struct Row {
    id: String,
    label: String,
    title: SharedString,
    cwd: Option<String>,
    excerpt: String,
    mtime: f64,
    turn_count: usize,
}

impl Row {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [
                self.title.as_str(),
                self.cwd.as_deref().unwrap_or_default(),
                &self.excerpt,
            ]
            .iter()
            .any(|s| s.to_lowercase().contains(query))
    }

    fn details(&self) -> String {
        let date = chrono::DateTime::from_timestamp(self.mtime as i64, 0)
            .map(|time| {
                time.with_timezone(&chrono::Local)
                    .format(tr("%-m月%-d日 %H:%M"))
                    .to_string()
            })
            .unwrap_or_default();
        let count = self.turn_count;
        let messages = if count == 1 {
            tr("1 条消息").to_owned()
        } else {
            format_text!("{count} 条消息", "{count} messages")
        };
        format!("{} · {messages} · {date}", self.label)
    }
}

#[derive(Default, Deserialize)]
struct Page {
    sessions: Vec<Row>,
    next_offset: Option<usize>,
    host: String,
    unreadable: usize,
}

impl Page {
    fn append(&mut self, page: Self, offset: usize) {
        // Files can move between pages as the source app writes new turns.
        let mut seen: HashSet<_> = self.sessions.iter().map(|row| row.id.clone()).collect();
        self.sessions.extend(
            page.sessions
                .into_iter()
                .filter(|row| !row.id.is_empty() && seen.insert(row.id.clone())),
        );
        self.next_offset = page.next_offset.filter(|&next| next > offset);
        self.unreadable += page.unreadable;
        self.host = page.host;
    }
}

#[derive(Deserialize)]
struct Preview {
    messages: Vec<Turn>,
    truncated: bool,
    already_imported: Option<String>,
}

#[derive(Deserialize)]
struct Turn {
    role: String,
    content: SharedString,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Request {
    List(usize),
    Preview,
    Import,
}

#[derive(Default)]
struct Browser {
    source: Option<&'static str>,
    page: Page,
    selected: Option<usize>,
    preview: Option<Preview>,
    pending: Option<(Uuid, Request)>,
    error: Option<String>,
}

impl Browser {
    fn selected(&self) -> Option<&Row> {
        self.page.sessions.get(self.selected?)
    }

    fn importing(&self) -> bool {
        matches!(self.pending, Some((_, Request::Import)))
    }

    fn request(&self, action: Request, profile: &str) -> Option<(&'static str, Value)> {
        let (method, mut params) = match action {
            Request::List(offset) => (
                "session.foreign.list",
                json!({"source": self.source, "offset": offset}),
            ),
            Request::Preview => (
                "session.foreign.preview",
                json!({"id": self.selected()?.id}),
            ),
            Request::Import => {
                self.preview.as_ref()?;
                ("session.foreign.import", json!({"id": self.selected()?.id}))
            }
        };
        if !profile.is_empty() {
            params["profile"] = json!(profile);
        }
        Some((method, params))
    }

    // A reply can arrive after Back, a source change or a new dialog.
    fn take_request(&mut self, ticket: Uuid) -> Option<Request> {
        if self.pending?.0 != ticket {
            return None;
        }
        self.pending.take().map(|(_, request)| request)
    }

    fn apply(
        &mut self,
        action: Request,
        response: &Value,
        profile: &str,
    ) -> Result<Option<Summary>, &'static str> {
        match action {
            Request::List(offset) => {
                let page = Page::deserialize(response).map_err(|_| tr("无法读取会话列表"))?;
                self.page.append(page, offset);
            }
            Request::Preview => {
                let preview = Preview::deserialize(response)
                    .ok()
                    .filter(|p| !p.messages.is_empty())
                    .ok_or(tr("无法读取会话预览"))?;
                self.preview = Some(preview);
            }
            Request::Import => {
                let summary = Summary::from_wire(&json!({
                    "id": response["session_id"],
                    "title": self.selected().map(|row| &row.title),
                    "profile": profile,
                }))
                .ok_or(tr("网关未返回导入后的会话标识"))?;
                return Ok(Some(summary));
            }
        }
        Ok(None)
    }
}

pub(super) struct ImportDialog {
    profile: String,
    focus: Option<FocusHandle>,
    search: Entity<InputState>,
    _changes: Subscription,
    scroll: ScrollHandle,
    browser: Browser,
}

impl Desktop {
    pub(super) fn open_session_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.out.is_none()
            || self.import_unavailable
            || self.session_import.is_some()
            || self.session_dialog.is_some()
        {
            return;
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索已加载的会话")));
        let changes = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(dialog) = &this.session_import {
                    dialog.scroll.scroll_to_item(0);
                }
                cx.notify();
            }
        });
        self.session_import = Some(ImportDialog {
            profile: self.active_profile().to_owned(),
            focus: window.focused(cx),
            search: search.clone(),
            _changes: changes,
            scroll: ScrollHandle::new(),
            browser: Browser::default(),
        });
        search.update(cx, |input, cx| input.focus(window, cx));
        self.request_import(Request::List(0), cx);
    }

    pub(super) fn close_session_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .session_import
            .as_ref()
            .is_some_and(|d| d.browser.importing())
        {
            return;
        }
        if let Some(dialog) = self.session_import.take() {
            dialog
                .focus
                .as_ref()
                .unwrap_or(&self.workspace_focus)
                .focus(window, cx);
            cx.notify();
        }
    }

    fn change_import_source(&mut self, source: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.session_import else {
            return;
        };
        if dialog.browser.importing() {
            return;
        }
        dialog.browser = Browser {
            source,
            ..Default::default()
        };
        dialog.scroll = ScrollHandle::new();
        self.request_import(Request::List(0), cx);
    }

    fn request_import(&mut self, action: Request, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.session_import else {
            return;
        };
        if dialog.browser.pending.is_some() {
            return;
        }
        let Some((method, params)) = dialog.browser.request(action, &dialog.profile) else {
            return;
        };
        let ticket = Uuid::new_v4();
        dialog.browser.error = None;
        dialog.browser.pending = Some((ticket, action));
        if !self.call(method, params, Call::SessionImport(ticket)) {
            self.lost_import_request(ticket, false);
        }
        cx.notify();
    }

    pub(super) fn lost_import_request(&mut self, ticket: Uuid, timeout: bool) {
        if let Some(dialog) = &mut self.session_import
            && dialog.browser.take_request(ticket).is_some()
        {
            dialog.browser.error = Some(
                if timeout {
                    tr("网关连接超时")
                } else {
                    tr("连接已断开")
                }
                .into(),
            );
        }
    }

    pub(super) fn finish_import_request(
        &mut self,
        ticket: Uuid,
        response: &Value,
        error: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unsupported = error.is_some_and(|error| error["code"] == -32601);
        self.import_unavailable |= unsupported;
        let Some(dialog) = &mut self.session_import else {
            return;
        };
        let Some(action) = dialog.browser.take_request(ticket) else {
            return;
        };
        if unsupported {
            self.close_session_import(window, cx);
            self.banner = Some(tr("当前网关不支持此操作").into());
            return;
        }
        if let Some(error) = error {
            dialog.browser.error = Some(rpc_error(error));
            return;
        }
        match dialog.browser.apply(action, response, &dialog.profile) {
            Ok(Some(summary)) => {
                self.close_session_import(window, cx);
                let summary = self
                    .profile_summary(&summary.profile, &summary.id)
                    .cloned()
                    .unwrap_or(summary);
                self.open_session(&summary, true, window, cx);
                if self.archived_only && response["already_imported"] == false {
                    self.set_archived_only(false, window, cx);
                } else {
                    self.fetch_list(0, false, window, cx);
                }
            }
            Ok(None) => {}
            Err(error) => dialog.browser.error = Some(error.into()),
        }
    }
}

fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .text_color(ink(MUTED))
        .child(text.into())
}

impl Desktop {
    pub(super) fn session_import_body(
        &self,
        dialog: &ImportDialog,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let browser = &dialog.browser;
        let profile = self.profile_label(&dialog.profile);
        let host = &browser.page.host;
        let destination = format_text!(
            "导入到配置档案「{profile}」",
            "Import into profile “{profile}”"
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .h((window.viewport_size().height - px(125.)).min(px(510.)))
            .text_size(px(13.))
            .text_color(ink(INK))
            .child(
                hint(if host.is_empty() {
                    destination
                } else {
                    format_text!(
                        "来源主机 {host} · {destination}",
                        "Host {host} · {destination}"
                    )
                })
                .truncate()
                .flex_none(),
            )
            .child(if let Some(row) = browser.selected() {
                self.import_preview(browser, row, cx)
            } else {
                self.import_list(dialog, cx)
            })
            .children(
                browser
                    .error
                    .clone()
                    .map(|error| hint(error).text_color(ink(DANGER)).flex_none()),
            )
    }

    fn import_list(&self, dialog: &ImportDialog, cx: &mut Context<Self>) -> Div {
        let browser = &dialog.browser;
        let source = browser.source;
        let query = dialog.search.read(cx).value().trim().to_lowercase();
        let sources = segments(
            "import-source",
            [
                (None, tr("全部来源")),
                (Some("claude"), tr("Claude Code")),
                (Some("codex"), tr("Codex")),
            ],
            source,
            move |this, selected, _, cx| {
                if source != selected {
                    this.change_import_source(selected, cx);
                }
            },
            cx,
        );
        let mut rows = div()
            .id("import-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&dialog.scroll);
        let mut empty = true;
        for (index, row) in browser
            .page
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, row)| row.matches(&query))
        {
            empty = false;
            let detail = row
                .cwd
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&row.excerpt);
            rows = rows.child(
                div()
                    .id(("foreign-session", index))
                    .px_2()
                    .py_2()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(SELECTED)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().flex_1().truncate().child(row.title.clone()))
                            .child(hint(row.details()).flex_none()),
                    )
                    .child(hint(compact_preview(detail, 120)).truncate())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(dialog) = &mut this.session_import else {
                            return;
                        };
                        dialog.browser.selected = Some(index);
                        dialog.browser.pending = None;
                        this.workspace_focus.focus(window, cx);
                        this.request_import(Request::Preview, cx);
                    })),
            );
        }
        if empty && browser.pending.is_none() && browser.error.is_none() {
            rows = rows.child(
                hint(if query.is_empty() {
                    tr("没有可导入的会话")
                } else {
                    tr("没有匹配的会话")
                })
                .p_2(),
            );
        }
        let next = browser.page.next_offset;
        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .when(browser.page.unreadable > 0, |bar| {
                bar.child(hint(tr("已跳过无法读取的会话")))
            })
            .child(div().flex_1())
            .when(browser.pending.is_some(), |bar| {
                bar.child(hint(tr("正在读取会话…")))
            })
            .when(
                browser.pending.is_none() && (next.is_some() || browser.error.is_some()),
                |bar| {
                    bar.child(
                        control(
                            "import-more",
                            if browser.error.is_some() {
                                tr("重试")
                            } else {
                                tr("加载更多")
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request_import(Request::List(next.unwrap_or(0)), cx)
                        })),
                    )
                },
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap_2()
                    .child(sources)
                    .child(div().flex_1().min_w_0().child(text_field(&dialog.search)))
                    .child(
                        icon_button("refresh-import", icons::REFRESH, tr("刷新")).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.change_import_source(source, cx)
                            }),
                        ),
                    ),
            )
            .child(rows)
            .child(footer)
    }

    fn import_preview(&self, browser: &Browser, row: &Row, cx: &mut Context<Self>) -> Div {
        let mut messages = div()
            .id("import-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut footer = div()
            .flex()
            .items_center()
            .flex_none()
            .gap_2()
            .child(control("import-back", tr("返回")).on_click(cx.listener(
                |this, _, window, cx| {
                    let Some(dialog) = &mut this.session_import else {
                        return;
                    };
                    if dialog.browser.importing() {
                        return;
                    }
                    dialog.browser.selected = None;
                    dialog.browser.preview = None;
                    dialog.browser.pending = None;
                    dialog.browser.error = None;
                    dialog
                        .search
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                },
            )))
            .child(div().flex_1());
        if let Some(preview) = &browser.preview {
            if preview.truncated {
                messages = messages.child(hint(tr("预览仅显示部分内容。")).pb_2());
            }
            for turn in &preview.messages {
                let user = turn.role == "user";
                let label = if user {
                    tr("用户").to_owned()
                } else {
                    row.label.clone()
                };
                messages = messages.child(
                    div()
                        .pb_3()
                        .child(hint(label).text_color(ink(if user { ACCENT } else { MUTED })))
                        .child(div().w_full().child(turn.content.clone())),
                );
            }
            let existing = preview.already_imported.is_some();
            let label = if browser.importing() {
                tr("正在导入…")
            } else if existing {
                tr("打开会话")
            } else {
                tr("导入并打开")
            };
            footer = footer
                .child(hint(if existing {
                    tr("已导入，将打开之前保存的副本。")
                } else {
                    tr("导入会创建副本，不会修改原会话。")
                }))
                .child(
                    primary("confirm-import", label, !browser.importing()).on_click(
                        cx.listener(|this, _, _, cx| this.request_import(Request::Import, cx)),
                    ),
                );
        } else if browser.pending.is_some() {
            messages = messages.child(hint(tr("正在读取预览…")));
        } else {
            footer =
                footer.child(control("retry-preview", tr("重试")).on_click(
                    cx.listener(|this, _, _, cx| this.request_import(Request::Preview, cx)),
                ));
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(row.title.clone()),
            )
            .child(hint(row.details()).flex_none())
            .child(messages)
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str) -> Value {
        json!({
            "host":"gateway", "next_offset":25, "unreadable":1,
            "sessions":[{
                "id":id, "source":"codex", "label":"Codex CLI", "title":"Make tea",
                "cwd":"/Work", "mtime":1234.5, "turn_count":2, "excerpt":"Green tea"
            }]
        })
    }

    #[test]
    fn uses_gateway_offsets_and_filters_the_loaded_history() {
        let mut browser = Browser::default();
        assert_eq!(
            browser.request(Request::List(0), ""),
            Some(("session.foreign.list", json!({"source":null, "offset":0})))
        );
        browser.source = Some("codex");
        browser.apply(Request::List(0), &page("a"), "work").unwrap();
        let offset = browser.page.next_offset.unwrap();
        assert_eq!(
            browser.request(Request::List(offset), "work"),
            Some((
                "session.foreign.list",
                json!({"source":"codex", "offset":25, "profile":"work"})
            ))
        );
        let mut more = page("b");
        more["sessions"]
            .as_array_mut()
            .unwrap()
            .push(page("a")["sessions"][0].clone());
        more["next_offset"] = Value::Null;
        browser.apply(Request::List(offset), &more, "work").unwrap();
        assert_eq!(browser.page.sessions.len(), 2);
        assert_eq!(browser.page.unreadable, 2);
        assert_eq!(browser.page.next_offset, None);
        let row = &browser.page.sessions[1];
        assert_eq!(row.id, "b");
        assert!(row.matches("make") && row.matches("green") && row.matches("/work"));
        assert!(!row.matches("coffee"));
    }

    #[test]
    fn preview_and_import_use_foreign_handle_but_open_the_returned_profile_session() {
        let mut browser = Browser::default();
        browser
            .apply(Request::List(0), &page("opaque"), "work")
            .unwrap();
        browser.selected = Some(0);
        let params = json!({"id":"opaque", "profile":"work"});
        assert_eq!(
            browser.request(Request::Preview, "work"),
            Some(("session.foreign.preview", params.clone()))
        );
        assert!(
            browser
                .apply(
                    Request::Preview,
                    &json!({"messages":[],"truncated":false}),
                    "work"
                )
                .is_err()
        );
        assert!(browser.request(Request::Import, "work").is_none());
        browser
            .apply(
                Request::Preview,
                &json!({
                    "messages":[{"role":"assistant","content":"Ready!"}],
                    "total":2, "truncated":true, "already_imported":"saved"
                }),
                "work",
            )
            .unwrap();
        let preview = browser.preview.as_ref().unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.already_imported.as_deref(), Some("saved"));
        assert_eq!(
            browser.request(Request::Import, "work"),
            Some(("session.foreign.import", params))
        );
        assert!(
            browser
                .apply(Request::Import, &json!({"id":"opaque"}), "work")
                .is_err()
        );
        let summary = browser
            .apply(
                Request::Import,
                &json!({"session_id":"hermes", "already_imported":false}),
                "work",
            )
            .unwrap()
            .unwrap();
        assert_eq!(summary.id, "hermes");
        assert_eq!(summary.profile, "work");
        assert_eq!(summary.title.as_ref(), "Make tea");
    }

    #[test]
    fn late_preview_cannot_consume_another_request() {
        let ticket = Uuid::new_v4();
        let mut browser = Browser {
            pending: Some((ticket, Request::Import)),
            ..Default::default()
        };
        assert!(browser.take_request(Uuid::new_v4()).is_none());
        assert!(browser.importing());
        assert!(matches!(
            browser.take_request(ticket),
            Some(Request::Import)
        ));
        assert!(!browser.importing());
        assert!(browser.take_request(ticket).is_none());
    }
}
