#[path = "toolsets_api.rs"]
mod api;

use std::collections::HashSet;

use gpui::{
    Context, Div, Entity, FontWeight, ScrollHandle, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    switch::Switch,
};

use super::{Desktop, settings_view::SettingsPage, view::text_field};
use crate::{
    gateway::Gateway,
    i18n::{format_text, text as tr},
    style::MUTED,
    theme::{ink, rgb},
};
use api::{Action, Config, Failure, Models, Op, Provider, Reply, Toolset};

pub(super) struct Panel {
    gateway: Gateway,
    profile: String,
    search: Entity<InputState>,
    _watch: Subscription,
    rows: Option<Vec<Toolset>>,
    detail: Option<Detail>,
    missing: HashSet<Op>,
    notice: Option<&'static str>,
    job: Option<(Op, Task<()>)>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

#[derive(Default)]
struct Detail {
    name: String,
    config: Option<Config>,
    provider: Option<String>,
    models: Option<Models>,
    edit: Option<(String, Entity<InputState>)>,
    dirty: bool,
}

impl Detail {
    fn selected(&self) -> Option<&Provider> {
        let name = self.provider.as_ref()?;
        self.config.as_ref()?.providers.iter().find(|p| &p.name == name)
    }
}

impl Panel {
    pub(super) fn scroll(&self) -> &ScrollHandle {
        if self.detail.is_some() { &self.detail_scroll } else { &self.list_scroll }
    }

    fn supports(&self, op: Op) -> bool {
        !self.missing.contains(&op)
    }

    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn writing(&self) -> bool {
        self.job.as_ref().is_some_and(|(op, _)| !matches!(op, Op::List | Op::Config | Op::Models))
    }
}

impl Desktop {
    pub(super) fn sync_toolsets_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.settings_open && self.settings_view.page == SettingsPage::Toolsets;
        let Some(gateway) = self.gateway.as_ref().filter(|_| self.out.is_some()) else {
            self.settings_view.toolsets = None;
            return;
        };
        if let Some(panel) = &self.settings_view.toolsets
            && (visible || panel.writing())
            && panel.profile == self.active_profile()
            && panel.gateway.uses_same_connection(gateway)
        {
            return;
        }
        if !visible {
            self.settings_view.toolsets = None;
            return;
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索工具集或工具")));
        let watch = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(panel) = &this.settings_view.toolsets
            {
                panel.list_scroll.set_offset(Default::default());
                cx.notify();
            }
        });
        self.settings_view.toolsets = Some(Panel {
            gateway: gateway.clone(),
            profile: self.active_profile().to_owned(),
            search,
            _watch: watch,
            rows: None,
            detail: None,
            missing: Default::default(),
            notice: None,
            job: None,
            list_scroll: Default::default(),
            detail_scroll: Default::default(),
        });
        self.toolset_request("", Action::List, cx);
    }

    fn toolset_request(&mut self, name: &str, action: Action, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.settings_view.toolsets else { return };
        let op = action.op();
        if panel.busy() || !panel.supports(op) {
            return;
        }
        if !matches!(op, Op::Config | Op::Models) {
            panel.notice = None;
        }
        let gateway = panel.gateway.clone();
        let profile = panel.profile.clone();
        let name = name.to_owned();
        let target = name.clone();
        let request = self.runtime.spawn(async move { action.run(gateway, profile, target).await });
        let task = cx.spawn(async move |view, cx| {
            let result = request.await.unwrap_or(Err(Failure::Failed));
            let _ = view.update(cx, |this, cx| {
                this.toolset_reply(&name, op, result, cx);
                cx.notify();
            });
        });
        panel.job = Some((op, task));
        cx.notify();
    }

    fn toolset_reply(
        &mut self,
        name: &str,
        op: Op,
        result: Result<Reply, Failure>,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &mut self.settings_view.toolsets else { return };
        panel.job = None;
        if result.is_err() || matches!(result, Ok(Reply::Saved { .. })) {
            panel.scroll().set_offset(Default::default());
        }
        // A provider change can invalidate both the active marker and the
        // model catalog. Don't let a failed refresh leave stale write controls.
        if op == Op::Config
            && result.is_err()
            && let Some(detail) = &mut panel.detail
        {
            detail.config = None;
            detail.provider = None;
            detail.models = None;
        }
        match result {
            Ok(Reply::List(rows)) => panel.rows = Some(rows),
            Ok(Reply::Toggled { enabled, setup_started }) => {
                if let Some(row) = panel.rows.iter_mut().flatten().find(|row| row.name == name) {
                    row.enabled = enabled;
                }
                if setup_started {
                    panel.notice = Some(tr("工具集已启用，网关正在后台安装依赖"));
                    panel.list_scroll.set_offset(Default::default());
                }
                self.refresh_slash_connection(cx);
            }
            Ok(Reply::Config(config)) => {
                let Some(detail) = &mut panel.detail else { return };
                detail.config = Some(config);
                detail.models = None;
                if let Some(provider) = detail.selected() {
                    let action = Action::Models(provider.name.clone());
                    self.toolset_request(name, action, cx);
                } else {
                    detail.provider = None;
                }
            }
            Ok(Reply::Models(models)) => {
                if let Some(detail) = &mut panel.detail {
                    detail.models = models;
                }
            }
            Ok(Reply::SelectedModel(model)) => {
                if let Some(models) = panel.detail.as_mut().and_then(|d| d.models.as_mut()) {
                    models.current = Some(model);
                }
                panel.notice = Some(tr("已保存"));
            }
            Ok(Reply::Saved { .. }) | Err(Failure::Unconfirmed) => {
                if let Some(detail) = &mut panel.detail {
                    detail.edit = None;
                    detail.dirty = true;
                }
                panel.notice = Some(match result {
                    Err(_) => tr("无法确认任务结果，请稍后刷新"),
                    Ok(Reply::Saved { needs_auth: true }) => tr("请登录 Nous 并确认订阅包含此功能"),
                    _ if op == Op::Setup => tr("工具集安装任务已完成"),
                    _ => tr("已保存"),
                });
                self.refresh_slash_connection(cx);
                self.toolset_request(name, Action::Config, cx);
            }
            Err(Failure::Missing) => {
                panel.missing.insert(op);
                if op == Op::Env
                    && let Some(detail) = &mut panel.detail
                {
                    detail.edit = None;
                }
                if !matches!(op, Op::Config | Op::Models) {
                    panel.notice = Some(tr("当前网关不支持此操作"));
                }
            }
            Err(Failure::Failed) => {
                panel.notice = Some(match op {
                    Op::Setup => tr("安装失败，请查看网关日志"),
                    Op::List | Op::Config | Op::Models => tr("未收到网关响应，请刷新"),
                    _ => tr("操作失败，请检查配置或网关连接后重试"),
                });
            }
        }
    }

    fn toolset_back(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.settings_view.toolsets else { return };
        if panel.writing() {
            return;
        }
        panel.notice = None;
        panel.detail_scroll.set_offset(Default::default());
        let Some(detail) = &mut panel.detail else { return };
        if detail.edit.take().is_some() {
            cx.notify();
            return;
        }
        if detail.provider.take().is_some() {
            detail.models = None;
            // Keep a pending config refresh for the provider list.
            if matches!(panel.job, Some((Op::Models, _))) {
                panel.job = None;
            }
        } else {
            panel.job = None;
            let dirty = detail.dirty;
            panel.detail = None;
            if dirty {
                self.toolset_request("", Action::List, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn toolsets_preferences(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.));
        let Some(panel) = &self.settings_view.toolsets else {
            return body.child(tr("网关未连接"));
        };
        let profile = self.profile_label(&panel.profile);
        let mut header = div().flex().flex_wrap().gap_2().items_center();
        if panel.detail.is_some() {
            header = header.child(
                Button::new("toolsets-back")
                    .small()
                    .ghost()
                    .label(tr("返回"))
                    .disabled(panel.writing())
                    .on_click(cx.listener(|this, _, _, cx| this.toolset_back(cx))),
            );
        }
        header = header.child(
            div()
                .flex_1()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(format_text!("配置档案 · {profile}", "Profile · {profile}")),
        );
        let refresh = panel
            .detail
            .as_ref()
            .map_or(panel.supports(Op::List), |d| d.edit.is_none() && panel.supports(Op::Config));
        if refresh {
            header = header.child(
                Button::new("toolsets-refresh")
                    .small()
                    .ghost()
                    .label(tr("刷新"))
                    .disabled(panel.busy())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(panel) = &mut this.settings_view.toolsets else { return };
                        panel.notice = None;
                        if let Some(detail) = &panel.detail {
                            let name = detail.name.clone();
                            this.toolset_request(&name, Action::Config, cx);
                        } else {
                            this.toolset_request("", Action::List, cx);
                        }
                    })),
            );
        }
        body = body.child(header);
        if let Some((op, _)) = &panel.job {
            body = body.child(if *op == Op::Setup {
                tr("正在安装…")
            } else {
                tr("正在处理…")
            });
        }
        if let Some(notice) = panel.notice {
            body = body.child(notice);
        }
        if let Some(detail) = &panel.detail {
            return panel.detail_view(body, detail, cx);
        }
        panel.list(body, cx)
    }
}

fn row(title: &str, detail: &str) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .py_1()
        .min_h(px(40.))
        .border_b_1()
        .border_color(rgb(0xecf0f5))
        .child(
            div()
                .flex_1()
                .min_w(px(110.))
                .flex()
                .flex_col()
                .gap_1()
                .child(title.to_owned())
                .when(!detail.is_empty(), |info| info.child(muted(detail.to_owned()))),
        )
}

fn muted(text: String) -> Div {
    div().text_size(px(11.)).text_color(ink(MUTED)).child(text)
}

impl Panel {
    fn list(&self, mut body: Div, cx: &mut Context<Desktop>) -> Div {
        let Some(rows) = &self.rows else { return body };
        let query = self.search.read(cx).value().trim().to_lowercase();
        body = body.child(text_field(&self.search).cleanable(true));
        let mut found = false;
        for (index, toolset) in rows.iter().enumerate() {
            let title = toolset.title();
            let description = toolset.description.as_deref().unwrap_or("");
            if !query.is_empty()
                && ![title, &toolset.name, description]
                    .into_iter()
                    .chain(toolset.tools.iter().map(String::as_str))
                    .any(|s| s.to_lowercase().contains(&query))
            {
                continue;
            }
            found = true;
            let mut info = Vec::new();
            if let Some(platform) = toolset.platform_label.as_ref().or(toolset.platform.as_ref()) {
                info.push(platform.as_str());
            }
            if toolset.configured == Some(false) {
                info.push(tr("需要配置"));
            }
            if !self.supports(Op::Toggle) || !toolset.addressable() {
                info.push(if toolset.enabled { tr("已启用") } else { tr("已禁用") });
            }
            if !description.is_empty() {
                info.push(description);
            }
            let mut item = row(title, &info.join(" · "));
            if toolset.addressable() && (self.supports(Op::Config) || !toolset.tools.is_empty()) {
                let name = toolset.name.clone();
                item = item.child(
                    Button::new(("toolset-view", index))
                        .small()
                        .ghost()
                        .label(tr("查看"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(panel) = &mut this.settings_view.toolsets else { return };
                            panel.detail =
                                Some(Detail { name: name.clone(), ..Default::default() });
                            panel.notice = None;
                            panel.detail_scroll.set_offset(Default::default());
                            this.toolset_request(&name, Action::Config, cx);
                            cx.notify();
                        })),
                );
            }
            if self.supports(Op::Toggle) && toolset.addressable() {
                let name = toolset.name.clone();
                item = item.child(
                    Switch::new(("toolset-toggle", index))
                        .small()
                        .checked(toolset.enabled)
                        .accessibility_label(title.to_owned())
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                            this.toolset_request(&name, Action::Toggle(*enabled), cx);
                        })),
                );
            }
            body = body.child(item);
        }
        if !found {
            body = body.child(tr("没有匹配的工具集"));
        }
        body
    }

    fn detail_view(&self, mut body: Div, detail: &Detail, cx: &mut Context<Desktop>) -> Div {
        let Some(toolset) = self.rows.iter().flatten().find(|row| row.name == detail.name) else {
            return body;
        };
        body =
            body.child(div().font_weight(FontWeight::SEMIBOLD).child(toolset.title().to_owned()));
        if let Some(provider) = detail.selected() {
            return self.provider_view(body, detail, provider, cx);
        }
        if !toolset.tools.is_empty() {
            body = body.child(muted(toolset.tools.join(", ")));
        }
        let Some(config) = &detail.config else {
            return if self.supports(Op::Config) {
                body
            } else {
                body.child(tr("此工具集没有可用的配置项"))
            };
        };
        if !config.has_category || config.providers.is_empty() {
            return body.child(tr("此工具集没有可用的配置项"));
        }
        body = body.child(div().font_weight(FontWeight::SEMIBOLD).child(tr("提供商")));
        for (index, provider) in config.providers.iter().enumerate() {
            let name = provider.name.clone();
            body = body.child(
                row(&name, &config.summary(provider)).child(
                    Button::new(("toolset-provider", index))
                        .small()
                        .ghost()
                        .label(tr("配置"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(panel) = &mut this.settings_view.toolsets else { return };
                            let Some(detail) = &mut panel.detail else { return };
                            detail.provider = Some(name.clone());
                            panel.notice = None;
                            panel.detail_scroll.set_offset(Default::default());
                            let key = detail.name.clone();
                            this.toolset_request(&key, Action::Models(name.clone()), cx);
                            cx.notify();
                        })),
                ),
            );
        }
        body
    }

    fn provider_view(
        &self,
        mut body: Div,
        detail: &Detail,
        provider: &Provider,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let Some(config) = &detail.config else { return body };
        let busy = self.busy();
        let name = &detail.name;
        body = body.child(row(&provider.name, &config.summary(provider)));
        if let Some((key, input)) = &detail.edit {
            let name = name.clone();
            let key = key.clone();
            let field = input.clone();
            return body.child(key.clone()).child(text_field(input).disabled(busy)).child(
                div().flex().gap_2().child(
                    Button::new("toolset-save-key")
                        .small()
                        .label(tr("保存"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let value = field.read(cx).value().trim().to_owned();
                            if value.is_empty() {
                                if let Some(panel) = &mut this.settings_view.toolsets {
                                    panel.notice = Some(tr("请输入新值"));
                                    cx.notify();
                                }
                                return;
                            }
                            this.toolset_request(&name, Action::Env(key.clone(), value), cx);
                        })),
                ),
            );
        }
        if let Some(tag) = provider.tag.as_ref().filter(|s| !s.is_empty()) {
            body = body.child(muted(tag.clone()));
        }
        let active = config.active(provider, None);
        let mut controls = div().flex().flex_wrap().items_center().gap_2();
        if self.supports(Op::Provider) {
            if config.name == "web" && !provider.capabilities.is_empty() {
                for (index, cap) in provider.web_choices().enumerate() {
                    let name = name.clone();
                    let target = provider.name.clone();
                    controls = controls.child(
                        Button::new(("toolset-use-web", index))
                            .small()
                            .label(if cap == "search" {
                                tr("用于网页搜索")
                            } else {
                                tr("用于网页提取")
                            })
                            .disabled(busy || config.active(provider, Some(cap)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toolset_request(
                                    &name,
                                    Action::Provider(target.clone(), Some(cap)),
                                    cx,
                                );
                            })),
                    );
                }
            } else if !active {
                let name = name.clone();
                let target = provider.name.clone();
                controls = controls.child(
                    Button::new("toolset-use")
                        .small()
                        .label(tr("使用此提供商"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toolset_request(&name, Action::Provider(target.clone(), None), cx);
                        })),
                );
            }
        }
        if provider.needs_login() {
            controls = controls.child(
                Button::new("toolset-accounts")
                    .small()
                    .ghost()
                    .label(tr("提供商账号"))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(SettingsPage::Providers, window, cx);
                    })),
            );
        }
        if let Some(key) = provider.setup_key()
            && self.supports(Op::Setup)
        {
            let key = key.to_owned();
            let name = name.clone();
            controls = controls.child(
                Button::new("toolset-setup")
                    .small()
                    .label(if provider.status.as_deref() == Some("ready") {
                        tr("重新安装依赖")
                    } else {
                        tr("安装依赖")
                    })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toolset_request(&name, Action::Setup(key.clone()), cx);
                    })),
            );
        }
        body = body.child(controls);
        body = self.credentials(body, provider, cx);
        if let Some(catalog) = &detail.models {
            body = self.model_list(body, catalog, config, provider, cx);
        }
        body
    }

    fn credentials(&self, mut body: Div, provider: &Provider, cx: &mut Context<Desktop>) -> Div {
        let busy = self.busy();
        for (index, var) in provider.env_vars.iter().chain(&provider.alt_env_vars).enumerate() {
            let mut hints = vec![];
            if let Some(prompt) = var.prompt.as_deref().filter(|s| !s.is_empty() && *s != var.key) {
                hints.push(prompt);
            }
            hints.push(if var.is_set { "••••••••" } else { tr("未设置") });
            let mut item = row(&var.key, &hints.join(" · "));
            // The toolset env allowlist excludes alternate credentials.
            if index < provider.env_vars.len() && self.supports(Op::Env) {
                let key = var.key.clone();
                item = item.child(
                    Button::new(("toolset-edit", index))
                        .small()
                        .label(if var.is_set { tr("替换") } else { tr("添加") })
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(panel) = &mut this.settings_view.toolsets else { return };
                            if let Some(detail) = &mut panel.detail {
                                let field = cx.new(|cx| {
                                    InputState::new(window, cx).masked(true).placeholder(tr("新值"))
                                });
                                detail.edit = Some((key.clone(), field));
                                panel.notice = None;
                                panel.detail_scroll.set_offset(Default::default());
                                cx.notify();
                            }
                        })),
                );
            }
            body = body.child(item);
        }
        if !provider.env_vars.is_empty() || !provider.alt_env_vars.is_empty() {
            body = body.child(
                div().flex().child(
                    Button::new("toolset-keys")
                        .small()
                        .ghost()
                        .label(tr("管理 API 密钥"))
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_provider_keys(window, cx);
                        })),
                ),
            );
        }
        body
    }

    fn model_list(
        &self,
        mut body: Div,
        catalog: &Models,
        config: &Config,
        provider: &Provider,
        cx: &mut Context<Desktop>,
    ) -> Div {
        let name = &config.name;
        let active = config.active(provider, None);
        let busy = self.busy();
        body = body.child(div().font_weight(FontWeight::SEMIBOLD).child(tr("模型")));
        if !active {
            body = body.child(muted(tr("请先启用此提供商，再选择模型").into()));
        }
        for (index, model) in catalog.models.iter().enumerate() {
            let title = model.display.as_deref().filter(|s| !s.is_empty()).unwrap_or(&model.id);
            let mut tags = Vec::new();
            if catalog.default.as_ref() == Some(&model.id) {
                tags.push(tr("默认"));
            }
            tags.extend(
                [model.speed.as_deref(), model.strengths.as_deref(), model.price.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter(|s| !s.is_empty()),
            );
            let mut item = row(title, &tags.join(" · "));
            if active && catalog.current.as_ref().or(catalog.default.as_ref()) == Some(&model.id) {
                item = item.child(tr("当前模型"));
            } else if active && self.supports(Op::Model) {
                let name = name.clone();
                let target = provider.name.clone();
                let id = model.id.clone();
                item = item.child(
                    Button::new(("toolset-model", index))
                        .small()
                        .ghost()
                        .label(tr("选择"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toolset_request(
                                &name,
                                Action::Model(target.clone(), id.clone()),
                                cx,
                            );
                        })),
                );
            }
            body = body.child(item);
        }
        body
    }
}

impl Config {
    fn summary(&self, provider: &Provider) -> String {
        let mut tags = Vec::new();
        if self.name == "web" && !provider.capabilities.is_empty() {
            for cap in provider.web_choices() {
                if self.active(provider, Some(cap)) {
                    tags.push(if cap == "search" {
                        tr("网页搜索")
                    } else {
                        tr("网页提取")
                    });
                }
            }
        } else if self.active(provider, None) {
            tags.push(tr("当前提供商"));
        }
        tags.push(match provider.status.as_deref() {
            Some("needs_auth") if provider.auth_detail.as_deref() == Some("not_entitled") => {
                tr("订阅不包含此功能")
            }
            Some("needs_auth") => tr("需要登录"),
            Some("needs_keys") => tr("需要密钥"),
            Some("needs_setup") => tr("需要配置"),
            Some("ready") => tr("已就绪"),
            _ if provider.env_vars.iter().any(|v| !v.is_set) => tr("需要密钥"),
            _ => tr("状态未知"),
        });
        if let Some(badge) = provider.badge.as_deref().filter(|s| !s.is_empty()) {
            tags.push(badge);
        }
        tags.join(" · ")
    }
}

impl Toolset {
    fn title(&self) -> &str {
        let label = self.label.as_deref().filter(|s| !s.is_empty()).unwrap_or(&self.name);
        if crate::i18n::is_english() && !label.is_empty() && label != self.name {
            return label;
        }
        match self.name.as_str() {
            "web" => tr("网页搜索与提取"),
            "browser" => tr("浏览器自动化"),
            "terminal" => tr("终端与进程"),
            "file" => tr("文件操作"),
            "code_execution" => tr("代码执行"),
            "vision" => tr("图像分析"),
            "video" => tr("视频分析"),
            "image_gen" => tr("图像生成"),
            "video_gen" => tr("视频生成"),
            "x_search" => tr("X 搜索"),
            "tts" => tr("文字转语音"),
            "stt" => tr("语音转文字"),
            "skills" => tr("技能"),
            "todo" => tr("任务规划"),
            "kanban" => tr("任务看板"),
            "memory" => tr("记忆"),
            "session_search" => tr("搜索会话"),
            "connections" => tr("连接器"),
            "clarify" => tr("澄清问题"),
            "delegation" => tr("任务委派"),
            "cronjob" => tr("定时任务"),
            "computer_use" => tr("电脑使用"),
            _ => label,
        }
    }
}
