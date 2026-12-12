#[path = "provider_api.rs"]
mod api;

use std::{collections::HashSet, time::Instant};

use gpui::{
    Anchor, ClipboardItem, Context, Div, Entity, FontWeight, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use serde_json::{Value, json};

use super::{
    Desktop,
    settings_view::{SettingsPage, segments},
    view::{svg_symbol, text_field},
};
use crate::{
    i18n::{format_text, text as tr},
    icons,
    style::MUTED,
    theme::{ink, rgb},
};
use api::{Action, Catalog, Endpoint, Failure, Login, Probe, Reply, Scope};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Accounts,
    Keys,
    Endpoints,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Accounts => tr("账号"),
            Self::Keys => tr("API 密钥"),
            Self::Endpoints => tr("自定义接口"),
        }
    }

    fn failure(self, data: &Catalog) -> Option<&Failure> {
        match self {
            Self::Accounts => data.accounts.as_ref().err(),
            Self::Keys => data.keys.as_ref().err(),
            Self::Endpoints => data.endpoints.as_ref().err(),
        }
    }
}

const SECTIONS: [Section; 3] = [Section::Accounts, Section::Keys, Section::Endpoints];

type Field = Entity<InputState>;

enum Editor {
    Login { login: Login, callback: Field },
    Key { name: Field, value: Field, custom: bool },
    Endpoint { name: Field, url: Field, model: Field, key: Field, saved: Option<Endpoint> },
    Confirm { action: Action, id: String, label: String },
}

#[derive(Default)]
pub(super) struct Panel {
    scope: Option<Scope>,
    data: Option<Catalog>,
    section: Section,
    missing: HashSet<Action>,
    search: Option<Field>,
    _search_watch: Option<Subscription>,
    editor: Option<Editor>,
    watches: Vec<Subscription>,
    probe: Option<Probe>,
    notice: Option<&'static str>,
    job: Option<Task<()>>,
    poll: Option<Task<()>>,
}

impl Panel {
    fn supports(&self, action: Action) -> bool {
        !self.missing.contains(&action)
    }

    fn reset_editor(&mut self) {
        self.poll = None;
        self.editor = None;
        self.watches.clear();
        self.probe = None;
        self.notice = None;
    }

    fn input(
        &mut self,
        initial: &str,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Field {
        let input = cx.new(|cx| InputState::new(window, cx).masked(masked).default_value(initial.to_owned()));
        self.watches.push(cx.subscribe(&input, |this, field, event, cx| {
            if matches!(event, InputEvent::Change) {
                let panel = &mut this.settings_view.providers;
                // Changing a display name or choosing a model keeps the resolved URL
                // and discovered model list. A different host or key invalidates both.
                if !matches!(&panel.editor, Some(Editor::Endpoint { name, model, .. }) if *name == field || *model == field) {
                    panel.probe = None;
                }
                panel.notice = None;
                cx.notify();
            }
        }));
        input
    }

    fn edit_key(&mut self, key: Option<&str>, window: &mut Window, cx: &mut Context<Desktop>) {
        self.reset_editor();
        self.editor = Some(Editor::Key {
            name: self.input(key.unwrap_or_default(), false, window, cx),
            value: self.input("", true, window, cx),
            custom: key.is_none(),
        });
        cx.notify();
    }

    fn edit_endpoint(&mut self, saved: Option<Endpoint>, window: &mut Window, cx: &mut Context<Desktop>) {
        self.reset_editor();
        // A legacy endpoint may contain a token in its path. Only show the
        // origin for a read-only test and keep the original URL in the request.
        let origin = saved
            .as_ref()
            .and_then(|e| api::base_url(&e.base_url))
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        self.editor = Some(Editor::Endpoint {
            name: self.input(saved.as_ref().map_or("", |e| &e.name), false, window, cx),
            url: self.input(&origin, false, window, cx),
            model: self.input(saved.as_ref().map_or("", |e| &e.model), false, window, cx),
            key: self.input("", true, window, cx),
            saved,
        });
        cx.notify();
    }

    fn body(&self, action: Action, cx: &Context<Desktop>) -> Result<Value, &'static str> {
        let read = |field: &Field| field.read(cx).value().trim().to_owned();
        match self.editor.as_ref() {
            Some(Editor::Login { login, callback }) => {
                let code = read(callback);
                if code.is_empty() {
                    return Err(tr("请粘贴授权码或回调地址"));
                }
                Ok(json!({"session_id":login.session, "code":code}))
            }
            Some(Editor::Key { name, value, custom }) => {
                let name = read(name);
                if *custom
                    && self
                        .data
                        .as_ref()
                        .and_then(|d| d.keys.as_ref().ok())
                        .is_some_and(|keys| keys.contains_key(&name))
                {
                    return Err(tr("变量已存在，请从列表中修改"));
                }
                api::key_body(&name, &read(value))
            }
            Some(Editor::Endpoint { name, url, model, key, saved }) => {
                let name = read(name);
                let save = action == Action::SaveEndpoint;
                if save
                    && self
                        .data
                        .as_ref()
                        .and_then(|d| d.endpoints.as_ref().ok())
                        .is_some_and(|rows| api::endpoint_exists(rows, &name))
                {
                    return Err(tr("接口名称已存在，请更换名称"));
                }
                let url = saved.as_ref().map_or_else(|| read(url), |e| e.base_url.clone());
                api::endpoint_body(
                    &name,
                    &url,
                    &read(model),
                    &read(key),
                    saved.as_ref(),
                    self.probe.as_ref(),
                    save,
                )
            }
            _ => Err(tr("当前网关不支持此操作")),
        }
    }
}

impl Desktop {
    pub(super) fn open_provider_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(SettingsPage::Providers, window, cx);
        self.sync_provider_scope(window, cx);
        self.settings_view.providers.section = Section::Keys;
    }

    pub(super) fn sync_provider_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.settings_open && self.settings_view.page == SettingsPage::Providers;
        let panel = &self.settings_view.providers;
        let Some(gateway) = self.gateway.as_ref().filter(|_| visible && self.out.is_some()) else {
            if panel.scope.is_some() {
                self.settings_view.providers = Panel::default();
            }
            return;
        };
        if panel
            .scope
            .as_ref()
            .is_some_and(|s| s.profile == self.active_profile() && s.gateway.uses_same_connection(gateway))
        {
            return;
        }
        let scope = Scope { gateway: gateway.clone(), profile: self.active_profile().to_owned() };
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索提供商或环境变量")));
        let watch = cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.settings_view.providers = Panel {
            scope: Some(scope),
            search: Some(search),
            _search_watch: Some(watch),
            ..Default::default()
        };
        self.refresh_providers(cx);
    }

    fn refresh_providers(&mut self, cx: &mut Context<Self>) {
        let panel = &mut self.settings_view.providers;
        let Some(scope) = panel.scope.clone() else { return };
        let request = self.runtime.spawn(async move { scope.catalog().await });
        panel.job = Some(cx.spawn(async move |view, cx| {
            let data = request.await;
            let _ = view.update(cx, |this, cx| {
                let panel = &mut this.settings_view.providers;
                panel.job = None;
                if let Ok(data) = data {
                    if panel.section.failure(&data) == Some(&Failure::Missing) {
                        panel.section =
                            SECTIONS.into_iter().find(|s| s.failure(&data).is_none()).unwrap_or_default();
                    }
                    panel.data = Some(data);
                } else {
                    panel.notice = Some(tr("未收到网关响应，请刷新"));
                }
                cx.notify();
            });
        }));
    }

    fn provider_action(
        &mut self,
        action: Action,
        id: String,
        body: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.settings_view.providers;
        let Some(scope) = panel.scope.clone() else { return };
        if panel.job.is_some() || !panel.supports(action) {
            return;
        }
        let (id, session, delay) = if let Some(Editor::Login { login, .. }) = panel.editor.as_ref() {
            (login.provider.clone(), login.session.clone(), login.interval)
        } else {
            (id, String::new(), Default::default())
        };
        panel.poll = None;
        if action != Action::Poll {
            panel.notice = None;
        }
        let runtime = self.runtime.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            if action == Action::Poll {
                cx.background_executor().timer(delay).await;
            }
            let result = runtime
                .spawn(async move { scope.perform(action, &id, &session, body).await })
                .await
                .unwrap_or(Err(Failure::Failed));
            let _ = view.update_in(cx, |this, window, cx| {
                this.provider_reply(action, result, window, cx);
                cx.notify();
            });
        });
        if action == Action::Poll {
            panel.poll = Some(task);
        } else {
            panel.job = Some(task);
            cx.notify();
        }
    }

    fn provider_reply(
        &mut self,
        action: Action,
        result: Result<Reply, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.settings_view.providers;
        panel.job = None;
        panel.poll = None;
        match result {
            Ok(Reply::Login(login)) => {
                panel.editor = Some(Editor::Login { login, callback: panel.input("", true, window, cx) });
            }
            Ok(Reply::Pending) => panel.notice = None,
            Ok(Reply::Expired | Reply::Denied) => {
                panel.reset_editor();
                panel.notice = Some(if matches!(result, Ok(Reply::Expired)) {
                    tr("登录已过期，请重试")
                } else {
                    tr("登录未获授权")
                });
                return;
            }
            Ok(Reply::Probe(probe)) => {
                panel.notice = Some(probe.message());
                panel.probe = Some(probe);
                return;
            }
            Ok(Reply::Done) => {
                if let Some(Editor::Login { login, .. }) = panel.editor.as_mut() {
                    login.settled();
                }
                panel.reset_editor();
                panel.notice = Some(match action {
                    Action::Submit | Action::Poll => tr("登录成功"),
                    Action::Activate => tr("已设为默认接口"),
                    Action::RemoveKey | Action::RemoveEndpoint | Action::Disconnect => tr("已移除"),
                    _ => tr("已保存"),
                });
                if let Some(scope) = &panel.scope {
                    self.model_controls.forget_profile(&scope.profile);
                }
                self.refresh_providers(cx);
                self.load_profiles(window, cx);
                return;
            }
            Err(Failure::Missing) => {
                panel.missing.insert(action);
                if !matches!(action, Action::CheckKey | Action::CheckEndpoint | Action::Submit) {
                    panel.reset_editor();
                }
                panel.notice = Some(tr("当前网关不支持此操作"));
                if action != Action::Submit {
                    return;
                }
            }
            Err(Failure::Failed) => {
                panel.notice = Some(tr("操作失败，请检查配置或网关连接后重试"));
                if !matches!(action, Action::Poll | Action::Submit) {
                    return;
                }
            }
        }
        if let Some(Editor::Login { login, .. }) = &panel.editor {
            if Instant::now() >= login.expires {
                panel.reset_editor();
                panel.notice = Some(tr("登录已过期，请重试"));
            } else {
                self.provider_action(Action::Poll, String::new(), None, window, cx);
            }
        }
    }
}

const MASK: &str = "••••••••";

fn row(title: String, detail: String) -> Div {
    div().flex().items_center().gap_2().py_1().min_h(px(40.)).border_b_1().border_color(rgb(0xecf0f5)).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().truncate().child(title))
            .child(div().text_size(px(11.)).text_color(ink(MUTED)).child(detail)),
    )
}

fn field(label: &'static str, input: &Field, disabled: bool) -> Div {
    div().flex().flex_col().gap_1().child(label).child(text_field(input).disabled(disabled))
}

impl Desktop {
    pub(super) fn provider_preferences(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.settings_view.providers;
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.));
        let Some(scope) = &panel.scope else {
            return body.child(tr("网关未连接"));
        };
        let busy = panel.job.is_some();
        let profile = self.profile_label(&scope.profile);
        body = body.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format_text!("配置档案 · {profile}", "Profile · {profile}")),
                )
                .when(panel.editor.is_none(), |header| {
                    header.child(
                        Button::new("providers-refresh")
                            .small()
                            .ghost()
                            .label(tr("刷新"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_view.providers.notice = None;
                                this.refresh_providers(cx);
                                cx.notify();
                            })),
                    )
                }),
        );
        if busy {
            body = body.child(tr("正在处理…"));
        }
        if let Some(notice) = panel.notice {
            body = body.child(notice);
        }
        if let Some(editor) = &panel.editor {
            return body.child(panel.form(editor, cx));
        }
        let Some(data) = &panel.data else {
            return body;
        };
        let sections = SECTIONS
            .into_iter()
            .filter(|s| s.failure(data) != Some(&Failure::Missing))
            .map(|s| (s, s.label()))
            .collect::<Vec<_>>();
        if sections.is_empty() {
            return body.child(tr("当前网关不支持此操作"));
        }
        body = body.child(div().flex().child(segments(
            "provider-section",
            sections,
            panel.section,
            |this, section, _, _| {
                this.settings_view.providers.section = section;
                this.settings_view.providers.notice = None;
            },
            cx,
        )));
        if panel.section.failure(data).is_some() {
            return body.child(tr("未收到网关响应，请刷新"));
        }
        match panel.section {
            Section::Accounts => panel.accounts(body, data, cx),
            Section::Keys => panel.keys(body, data, cx),
            Section::Endpoints => panel.endpoints(body, data, cx),
        }
    }
}

impl Panel {
    fn accounts(&self, mut body: Div, data: &Catalog, cx: &mut Context<Desktop>) -> Div {
        let busy = self.job.is_some();
        for (index, account) in data.accounts.iter().flatten().enumerate() {
            let id = account.id.clone();
            let logged_in = account.status.logged_in;
            let external = account.flow == "external";
            let status = if account.status.inherited {
                tr("使用默认配置档案的登录凭据")
            } else if account.status.source.as_deref() == Some("env_var") {
                tr("使用环境变量中的密钥")
            } else if logged_in {
                tr("已登录")
            } else {
                tr("未登录")
            };
            let mut item = row(account.name.clone(), status.into());
            if matches!(account.flow.as_str(), "device_code" | "pkce")
                && self.supports(Action::Start)
                && self.supports(Action::Poll)
            {
                item = item.child(
                    Button::new(("provider-login", index))
                        .small()
                        .disabled(busy)
                        .label(if logged_in { tr("重新登录") } else { tr("登录") })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.provider_action(Action::Start, id.clone(), None, window, cx);
                        })),
                );
            }
            if logged_in
                && account.disconnectable.unwrap_or(!external)
                && !account.status.inherited
                && account.status.source.as_deref() != Some("env_var")
                && self.supports(Action::Disconnect)
            {
                item = item.child(self.remove(index, Action::Disconnect, &account.id, &account.name, cx));
            }
            body = body.child(item);
            if external
                && !logged_in
                && let Some(command) = &account.cli_command
            {
                body = body.child(div().text_color(ink(MUTED)).child(format_text!(
                    "在网关终端运行 {command}",
                    "Run {command} in the gateway terminal"
                )));
            }
        }
        if data.accounts.as_ref().is_ok_and(Vec::is_empty) {
            body = body.child(tr("暂无可用账号"));
        }
        body
    }

    fn keys(&self, mut body: Div, data: &Catalog, cx: &mut Context<Desktop>) -> Div {
        let busy = self.job.is_some();
        let Some(search) = self.search.as_ref() else {
            return body;
        };
        let query = search.read(cx).value().trim().to_lowercase();
        body = body.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().flex_1().min_w_0().child(text_field(search).cleanable(true)))
                .when(self.supports(Action::SaveKey), |line| {
                    line.child(
                        Button::new("provider-add-key")
                            .small()
                            .label(tr("添加变量"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings_view.providers.edit_key(None, window, cx);
                            })),
                    )
                }),
        );
        let mut keys = data
            .keys
            .iter()
            .flatten()
            .filter(|(name, key)| {
                !key.channel_managed
                    && (name.to_lowercase().contains(&query)
                        || key
                            .provider_label
                            .as_ref()
                            .is_some_and(|label| label.to_lowercase().contains(&query)))
            })
            .collect::<Vec<_>>();
        keys.sort_by_key(|(_, key)| !key.is_set);
        if keys.is_empty() {
            body = body.child(tr("没有匹配的环境变量"));
        }
        for (index, (key, info)) in keys.into_iter().enumerate() {
            let name = key.clone();
            let mask = if info.is_set { MASK } else { tr("未设置") };
            let detail = match info.provider_label.as_deref() {
                Some(label) if !label.is_empty() => format!("{label} · {mask}"),
                _ => mask.to_owned(),
            };
            let mut item = row(key.clone(), detail);
            if self.supports(Action::SaveKey) || self.supports(Action::CheckKey) {
                item = item.child(
                    Button::new(("provider-edit-key", index))
                        .small()
                        .disabled(busy)
                        .label(if !self.supports(Action::SaveKey) {
                            tr("验证")
                        } else if info.is_set {
                            tr("替换")
                        } else {
                            tr("添加")
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings_view.providers.edit_key(Some(&name), window, cx);
                        })),
                );
            }
            if info.is_set && self.supports(Action::RemoveKey) {
                item = item.child(self.remove(index, Action::RemoveKey, key, key, cx));
            }
            body = body.child(item);
        }
        body
    }

    fn endpoints(&self, mut body: Div, data: &Catalog, cx: &mut Context<Desktop>) -> Div {
        let busy = self.job.is_some();
        if self.supports(Action::SaveEndpoint) {
            body = body.child(
                div().flex().child(
                    Button::new("provider-add-endpoint")
                        .small()
                        .label(tr("添加 OpenAI 兼容接口"))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.settings_view.providers.edit_endpoint(None, window, cx);
                        })),
                ),
            );
        }
        for (index, endpoint) in data.endpoints.iter().flatten().enumerate() {
            let title = if endpoint.is_current {
                format_text!("{} · 默认", "{} · Default", endpoint.name)
            } else {
                endpoint.name.clone()
            };
            let mut detail = endpoint.model.clone();
            if let Some(base) = api::base_url(&endpoint.base_url) {
                detail.push_str(&format!(" · {}", base.origin().ascii_serialization()));
            }
            if endpoint.has_api_key {
                detail.push_str(&format!(" · {MASK}"));
            }
            let mut item = row(title, detail);
            if self.supports(Action::CheckEndpoint) && api::base_url(&endpoint.base_url).is_some() {
                let endpoint = endpoint.clone();
                item = item.child(
                    Button::new(("provider-check", index))
                        .small()
                        .ghost()
                        .label(tr("验证"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings_view.providers.edit_endpoint(Some(endpoint.clone()), window, cx);
                        })),
                );
            }
            if !endpoint.is_current && self.supports(Action::Activate) {
                let id = endpoint.id.clone();
                item = item.child(
                    Button::new(("provider-activate", index))
                        .small()
                        .label(tr("设为默认"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.provider_action(Action::Activate, id.clone(), None, window, cx);
                        })),
                );
            }
            if endpoint.source.as_deref() != Some("direct-config") && self.supports(Action::RemoveEndpoint) {
                item =
                    item.child(self.remove(index, Action::RemoveEndpoint, &endpoint.id, &endpoint.name, cx));
            }
            body = body.child(item);
        }
        if data.endpoints.as_ref().is_ok_and(Vec::is_empty) {
            body = body.child(tr("暂无自定义接口"));
        }
        body
    }

    fn remove(
        &self,
        index: usize,
        action: Action,
        id: &str,
        label: &str,
        cx: &mut Context<Desktop>,
    ) -> Button {
        let (id, label) = (id.to_owned(), label.to_owned());
        Button::new(("provider-remove", index))
            .small()
            .ghost()
            .label(tr("移除"))
            .disabled(self.job.is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                let panel = &mut this.settings_view.providers;
                panel.reset_editor();
                panel.editor = Some(Editor::Confirm { action, id: id.clone(), label: label.clone() });
                cx.notify();
            }))
    }

    fn submit(&self, action: Action, cx: &mut Context<Desktop>) -> Button {
        let (id, label) = match action {
            Action::CheckKey | Action::CheckEndpoint => ("provider-validate", tr("验证")),
            Action::Submit => ("provider-submit", tr("提交授权码")),
            _ => ("provider-save", tr("保存")),
        };
        let rejected = action == Action::SaveKey && self.probe.as_ref().is_some_and(|p| !p.ok && p.reachable);
        Button::new(id).small().label(label).disabled(self.job.is_some() || rejected).on_click(cx.listener(
            move |this, _, window, cx| match this.settings_view.providers.body(action, cx) {
                Ok(body) => this.provider_action(action, String::new(), Some(body), window, cx),
                Err(message) => {
                    this.settings_view.providers.notice = Some(message);
                    cx.notify();
                }
            },
        ))
    }

    fn form(&self, editor: &Editor, cx: &mut Context<Desktop>) -> Div {
        let mut form = div().flex().flex_col().gap_3().max_w(px(650.));
        let mut buttons = div().flex().items_center().gap_2();
        let busy = self.job.is_some();
        match editor {
            Editor::Login { login, callback } => {
                let url = login.url.to_string();
                form = form
                    .child(format_text!("等待登录 · {}", "Waiting for sign-in · {}", login.provider))
                    .child(div().truncate().child(login.url[..url::Position::BeforeQuery].to_owned()))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("provider-open")
                                    .small()
                                    .label(tr("在浏览器中登录"))
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(copy_button("provider-url", tr("复制链接"), login.url.to_string())),
                    );
                if let Some(code) = &login.code {
                    form = form.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format_text!("设备代码 · {code}", "Device code · {code}")),
                            )
                            .child(copy_button("provider-code", tr("复制代码"), code.clone())),
                    );
                }
                if login.pkce && self.supports(Action::Submit) {
                    form = form.child(field(tr("未自动完成登录时，请粘贴授权码或回调地址"), callback, busy));
                    buttons = buttons.child(self.submit(Action::Submit, cx));
                }
            }
            Editor::Key { name, value, custom } => {
                form = form.child(field(tr("环境变量名"), name, busy || !custom)).child(field(
                    tr("新值"),
                    value,
                    busy,
                ));
                if self.supports(Action::CheckKey) {
                    buttons = buttons.child(self.submit(Action::CheckKey, cx));
                }
                if self.supports(Action::SaveKey) {
                    buttons = buttons.child(self.submit(Action::SaveKey, cx));
                }
            }
            Editor::Endpoint { name, url, model, key, saved } => {
                let locked = busy || saved.is_some();
                form = form
                    .child(field(tr("接口名称"), name, locked))
                    .child(field(tr("接口地址"), url, locked))
                    .child(field(tr("默认模型"), model, locked))
                    .child(field(
                        if saved.as_ref().is_some_and(|e| e.has_api_key) {
                            tr("重新输入 API 密钥，仅用于验证")
                        } else {
                            tr("API 密钥（可选）")
                        },
                        key,
                        busy,
                    ));
                if let Some(probe) = self.probe.as_ref().filter(|p| p.ok && !p.models.is_empty()) {
                    let first = &probe.models[0];
                    let count = probe.models.len();
                    let mut found = div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(format_text!("发现 {count} 个模型", "Found {count} models"));
                    if saved.is_none() {
                        let field = model.clone();
                        let choices = probe.models.clone();
                        found = found.child(
                            Button::new("endpoint-choose-model")
                                .small()
                                .ghost()
                                .disabled(busy)
                                .label(tr("选择模型"))
                                .child(svg_symbol(icons::CHEVRON_DOWN, 12., MUTED))
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, cx| {
                                    menu = menu.scrollable(true).max_h(px(300.));
                                    let current = field.read(cx).value();
                                    for id in &choices {
                                        let field = field.clone();
                                        let choice = id.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(id.clone())
                                                .checked(current.as_str() == id)
                                                .on_click(move |_, window, cx| {
                                                    field.update(cx, |state, cx| {
                                                        state.set_value(choice.clone(), window, cx)
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }),
                        );
                    }
                    form = form.child(found);
                    if saved.is_none() && model.read(cx).value().trim().is_empty() {
                        form = form.child(format_text!(
                            "将使用 {first} 作为默认模型",
                            "Will use {first} as the default model"
                        ));
                    }
                }
                if self.supports(Action::CheckEndpoint) {
                    buttons = buttons.child(self.submit(Action::CheckEndpoint, cx));
                }
                if saved.is_none() && self.supports(Action::SaveEndpoint) {
                    buttons = buttons.child(self.submit(Action::SaveEndpoint, cx));
                }
            }
            Editor::Confirm { action, id, label } => {
                let (action, id) = (*action, id.clone());
                form = form.child(match action {
                    Action::Disconnect => {
                        format_text!("确认移除 {label} 的登录凭据？", "Remove credentials for {label}?")
                    }
                    Action::RemoveKey => {
                        format_text!("确认移除环境变量 {label}？", "Remove environment variable {label}?")
                    }
                    _ => format_text!("确认移除接口 {label}？", "Remove endpoint {label}?"),
                });
                buttons = buttons.child(
                    Button::new("provider-confirm")
                        .small()
                        .danger()
                        .disabled(busy)
                        .label(tr("确认移除"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let body = (action == Action::RemoveKey).then(|| json!({"key":id}));
                            this.provider_action(action, id.clone(), body, window, cx);
                        })),
                );
            }
        }
        form.child(buttons.child(
            Button::new("provider-cancel").small().ghost().label(tr("取消")).disabled(busy).on_click(
                cx.listener(|this, _, _, cx| {
                    this.settings_view.providers.reset_editor();
                    cx.notify();
                }),
            ),
        ))
    }
}

fn copy_button(id: &'static str, label: &'static str, value: String) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(value.clone())))
}
