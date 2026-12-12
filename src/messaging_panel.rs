#[path = "messaging_api.rs"]
mod api;
#[path = "messaging_qr.rs"]
mod qr;

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    ClipboardItem, Context, Div, Entity, FontWeight, ScrollHandle, Task, Window, div, img,
    prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::InputState,
    switch::Switch,
};

use super::{
    Desktop,
    media_view::MediaTexture,
    settings_view::{SettingsPage, setting_row},
    view::text_field,
};
use crate::{
    i18n::{format_text, text as tr},
    style::MUTED,
    theme::{ink, rgb},
};
use api::{
    Action, Catalog, Connection, Failure, Guide, Op, Platform, Reply, Scope, Session, Status,
};

pub(super) struct Panel {
    scope: Scope,
    catalog: Option<Catalog>,
    page: Page,
    missing: HashSet<Op>,
    job: Option<(Op, Task<()>)>,
    notice: Option<String>,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

enum Page {
    List,
    Edit(Editor),
    Setup(Setup),
}

struct Editor {
    index: usize,
    enabled: bool,
    fields: Vec<(Entity<InputState>, bool)>,
    advanced: bool,
}

struct Setup {
    guide: Guide,
    name: String,
    bot_name: Entity<InputState>,
    self_chat: bool,
    session: Option<Session>,
    qr: Option<(String, MediaTexture)>,
    link: Option<String>,
    ready: Option<(String, Entity<InputState>)>,
    retries: u8,
}

impl Panel {
    pub(super) fn scroll(&self) -> &ScrollHandle {
        if matches!(self.page, Page::List) { &self.list_scroll } else { &self.detail_scroll }
    }

    fn supports(&self, op: Op) -> bool {
        !self.missing.contains(&op)
    }

    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|(op, _)| !matches!(op, Op::Poll(_)))
    }

    fn writing(&self) -> bool {
        matches!(self.job, Some((Op::Install | Op::Apply(_) | Op::Save, _)))
    }

    fn show(&mut self, page: Page) {
        self.page = page;
        self.detail_scroll.set_offset(Default::default());
        self.notice = None;
        self.job = None;
    }

    fn edit(&mut self, index: usize, guided: bool, window: &mut Window, cx: &mut Context<Desktop>) {
        let Some(platform) = self.catalog.as_ref().and_then(|c| c.platforms.get(index)) else {
            return;
        };
        let page = if guided {
            let Some(guide) = platform.guide() else { return };
            Page::Setup(Setup {
                guide,
                name: platform.name.clone(),
                bot_name: cx.new(|cx| InputState::new(window, cx)),
                self_chat: platform.whatsapp_setup.as_ref().and_then(|s| s.mode.as_deref())
                    == Some("self-chat"),
                session: None,
                qr: None,
                link: None,
                ready: None,
                retries: 0,
            })
        } else {
            let fields = platform
                .env_vars
                .iter()
                .map(|field| {
                    let placeholder = if field.is_set && field.is_password {
                        "••••••••"
                    } else if field.is_set && !field.initial().is_empty() {
                        tr("保存时将清除该值")
                    } else if field.is_set {
                        tr("已设置，留空则保留原值")
                    } else {
                        tr("未设置")
                    };
                    (
                        cx.new(|cx| {
                            InputState::new(window, cx)
                                .masked(field.is_password)
                                .placeholder(placeholder)
                                .default_value(field.initial().to_owned())
                        }),
                        false,
                    )
                })
                .collect();
            Page::Edit(Editor { index, enabled: platform.enabled, fields, advanced: false })
        };
        self.show(page);
        cx.notify();
    }

    fn submission(&self, cx: &Context<Desktop>) -> Result<Action, Failure> {
        match &self.page {
            Page::Edit(editor) => {
                let platform =
                    &self.catalog.as_ref().ok_or(Failure::Failed)?.platforms[editor.index];
                let edits = editor
                    .fields
                    .iter()
                    .map(|(input, clear)| (input.read(cx).value().to_string(), *clear))
                    .collect();
                Ok(Action::Save(platform.id.clone(), platform.changes(editor.enabled, edits)?))
            }
            Page::Setup(setup) => {
                if let (Some(session), Some((_, users))) = (&setup.session, &setup.ready) {
                    setup.guide.apply(&session.id, &users.read(cx).value())
                } else if setup.session.is_none() {
                    Ok(setup.guide.start(&setup.bot_name.read(cx).value(), setup.self_chat))
                } else {
                    Err(Failure::Failed)
                }
            }
            Page::List => Err(Failure::Failed),
        }
    }
}

impl Desktop {
    pub(super) fn sync_messaging_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.settings_open && self.settings_view.page == SettingsPage::Messaging;
        let Some(gateway) = self.gateway.as_ref().filter(|_| self.out.is_some()) else {
            self.settings_view.messaging = None;
            return;
        };
        if let Some(panel) = &self.settings_view.messaging
            && (visible || panel.writing())
            && panel.scope.profile == self.active_profile()
            && panel.scope.gateway.uses_same_connection(gateway)
        {
            return;
        }
        self.settings_view.messaging = None;
        if !visible {
            return;
        }
        self.settings_view.messaging = Some(Panel {
            scope: Scope { gateway: gateway.clone(), profile: self.active_profile().to_owned() },
            catalog: None,
            page: Page::List,
            missing: Default::default(),
            job: None,
            notice: None,
            list_scroll: Default::default(),
            detail_scroll: Default::default(),
        });
        self.messaging_request(Action::List, window, cx);
    }

    fn messaging_request(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.settings_view.messaging else { return };
        let op = action.op();
        if panel.job.is_some() || !panel.supports(op) {
            return;
        }
        let scope = panel.scope.clone();
        let runtime = self.runtime.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            if matches!(op, Op::Poll(_)) {
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
            let result = runtime.spawn(action.run(scope)).await.unwrap_or(Err(Failure::Failed));
            let _ = view.update_in(cx, |this, window, cx| {
                this.messaging_reply(op, result, window, cx);
                cx.notify();
            });
        });
        panel.job = Some((op, task));
        if !matches!(op, Op::Poll(_) | Op::List) {
            panel.notice = None;
        }
        cx.notify();
    }

    fn messaging_reply(
        &mut self,
        op: Op,
        result: Result<Reply, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &mut self.settings_view.messaging else { return };
        panel.job = None;
        if !matches!(op, Op::Poll(_)) {
            panel.scroll().set_offset(Default::default());
        }
        match result {
            Ok(Reply::List(catalog)) => panel.catalog = Some(catalog),
            Ok(Reply::Test(connection, message)) => {
                let label = match connection {
                    Connection::Failed => tr("连接测试失败"),
                    Connection::Connected => tr("连接测试通过"),
                    Connection::NoUsers => tr("已连接，但尚未授权任何用户"),
                    Connection::Open => tr("已连接，所有用户均可访问"),
                };
                panel.notice = Some(if message.is_empty() {
                    label.into()
                } else {
                    format!("{label} · {message}")
                });
            }
            Ok(reply @ (Reply::Saved { .. } | Reply::Installed(_))) => {
                if let Page::Setup(setup) = &mut panel.page
                    && let Some(session) = &mut setup.session
                {
                    session.settled();
                }
                panel.show(Page::List);
                panel.catalog = None;
                panel.list_scroll.set_offset(Default::default());
                panel.notice = Some(match reply {
                    Reply::Installed(warnings) => {
                        std::iter::once(tr("平台已安装并启用").to_owned())
                            .chain(warnings)
                            .collect::<Vec<_>>()
                            .join(" · ")
                    }
                    Reply::Saved { incomplete: true, .. } => tr("已保存，请补全必填项").into(),
                    Reply::Saved { restart: true, .. } => {
                        tr("已保存，可能需要重启网关才能生效").into()
                    }
                    _ => tr("已保存").into(),
                });
                self.messaging_request(Action::List, window, cx);
            }
            Ok(Reply::Started(session, status)) => {
                let Page::Setup(setup) = &mut panel.page else { return };
                setup.session = Some(session);
                self.messaging_progress(status, window, cx);
            }
            Ok(Reply::Progress(status)) => self.messaging_progress(status, window, cx),
            Err(Failure::Retry)
                if matches!(op, Op::Poll(_))
                    && matches!(&panel.page, Page::Setup(s) if s.retries < 3) =>
            {
                let Page::Setup(setup) = &mut panel.page else { return };
                let Some(session) = &setup.session else { return };
                setup.retries += 1;
                panel.notice = Some(tr("暂时无法获取配对状态，正在重试…").into());
                let action = Action::Poll(setup.guide, session.id.clone());
                self.messaging_request(action, window, cx);
            }
            Err(error) => {
                if error == Failure::Missing {
                    panel.missing.insert(op);
                    if op == Op::List {
                        panel.catalog = None;
                    }
                }
                if error == Failure::Missing
                    || error == Failure::Expired
                    || matches!(op, Op::Poll(_))
                {
                    panel.show(Page::List);
                }
                panel.scroll().set_offset(Default::default());
                let message = match &error {
                    Failure::Missing => tr("当前网关不支持此操作"),
                    Failure::Expired => tr("配对已过期，请重新开始"),
                    _ if op == Op::Install => tr("安装失败，请查看网关日志"),
                    _ if op == Op::List => tr("未收到网关响应，请刷新"),
                    _ if matches!(op, Op::Start(_) | Op::Poll(_)) => {
                        tr("配对失败，请检查网关日志后重试")
                    }
                    _ => tr("操作失败，请检查配置或网关连接后重试"),
                };
                panel.notice = Some(match (error, panel.notice.take()) {
                    (_, Some(previous)) if op == Op::List => format!("{previous} · {message}"),
                    (Failure::Refused(reason), _) if !reason.is_empty() => {
                        format!("{message} · {reason}")
                    }
                    _ => message.to_owned(),
                });
            }
        }
    }

    fn messaging_progress(&mut self, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.settings_view.messaging else { return };
        let Page::Setup(setup) = &mut panel.page else { return };
        let Some(session) = &setup.session else { return };
        panel.notice = None;
        setup.retries = 0;
        match status {
            Status::Waiting { qr, link } => {
                // Telegram only includes its QR and link in the start reply.
                // WhatsApp can rotate the QR on any subsequent poll.
                if let Some(link) = link {
                    setup.link = Some(link);
                }
                if let Some(payload) = qr
                    && setup.qr.as_ref().is_none_or(|(old, _)| old != &payload)
                {
                    setup.qr =
                        qr::render(&payload).map(|image| (payload, MediaTexture::new(image, cx)));
                    if setup.qr.is_none() && setup.link.is_none() {
                        panel.show(Page::List);
                        panel.list_scroll.set_offset(Default::default());
                        panel.notice = Some(tr("无法生成配对二维码，请重试").into());
                        return;
                    }
                }
                let action = Action::Poll(setup.guide, session.id.clone());
                self.messaging_request(action, window, cx);
            }
            Status::Ready { account, owner } => {
                setup.qr = None;
                setup.link = None;
                setup.ready =
                    Some((account, cx.new(|cx| InputState::new(window, cx).default_value(owner))));
                panel.detail_scroll.set_offset(Default::default());
            }
        }
    }

    pub(super) fn messaging_preferences(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.));
        let Some(panel) = &self.settings_view.messaging else {
            return body.child(tr("网关未连接"));
        };
        let profile = self.profile_label(&panel.scope.profile);
        let mut header = controls();
        if !matches!(panel.page, Page::List) {
            header = header.child(
                Button::new("messaging-back")
                    .small()
                    .ghost()
                    .label(if matches!(panel.page, Page::Setup(_)) {
                        tr("取消")
                    } else {
                        tr("返回")
                    })
                    .disabled(panel.writing())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(panel) = &mut this.settings_view.messaging {
                            panel.show(Page::List);
                            cx.notify();
                        }
                    })),
            );
        }
        header = header.child(
            div()
                .flex_1()
                .min_w_0()
                .font_weight(FontWeight::SEMIBOLD)
                .child(format_text!("配置档案 · {profile}", "Profile · {profile}")),
        );
        if matches!(panel.page, Page::List) && panel.supports(Op::List) {
            header = header.child(
                Button::new("messaging-refresh")
                    .small()
                    .ghost()
                    .label(tr("刷新"))
                    .disabled(panel.busy())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(panel) = &mut this.settings_view.messaging {
                            panel.notice = None;
                        }
                        this.messaging_request(Action::List, window, cx);
                    })),
            );
        }
        body = body.child(header);
        if let Some((op, _)) = &panel.job
            && panel.busy()
        {
            body = body.child(match op {
                Op::Install => tr("正在安装…"),
                Op::Test => tr("正在测试"),
                _ => tr("正在处理…"),
            });
        }
        if let Some(notice) = &panel.notice {
            body = body.child(notice.clone());
        }
        match &panel.page {
            Page::List => panel.list(body, cx),
            Page::Edit(editor) => panel.form(body, editor, cx),
            Page::Setup(setup) => panel.setup_view(body, setup, cx),
        }
    }
}

fn controls() -> Div {
    div().flex().items_center().flex_wrap().gap_2()
}

fn muted(text: impl Into<String>) -> Div {
    div().text_size(px(11.)).text_color(ink(MUTED)).child(text.into())
}

fn row(title: &str, detail: String) -> Div {
    controls().py_1().min_h(px(40.)).border_b_1().border_color(rgb(0xecf0f5)).child(
        div()
            .flex_1()
            .min_w(px(110.))
            .flex()
            .flex_col()
            .gap_1()
            .child(title.to_owned())
            .child(muted(detail)),
    )
}

impl Platform {
    fn status(&self) -> &'static str {
        if !self.editable() {
            return tr("由网关管理");
        }
        if !self.enabled {
            return tr("已禁用");
        }
        if !self.configured {
            return tr("需要配置");
        }
        match self.state.as_deref() {
            Some("connected") => tr("已连接"),
            Some("connecting" | "retrying") => tr("正在连接"),
            Some("gateway_stopped") => tr("网关未运行"),
            Some("pending_restart") => tr("等待重启网关"),
            Some("fatal" | "startup_failed" | "error" | "disconnected") => tr("未连接"),
            _ => tr("已配置"),
        }
    }
}

impl Panel {
    fn list(&self, mut body: Div, cx: &mut Context<Desktop>) -> Div {
        let Some(catalog) = &self.catalog else { return body };
        if catalog.platforms.is_empty() && catalog.available.is_empty() {
            return body.child(tr("暂无可用的消息平台"));
        }
        for (index, platform) in catalog.platforms.iter().enumerate() {
            let mut detail = platform.status().to_owned();
            if let Some(desc) = platform.description.as_ref().filter(|s| !s.is_empty()) {
                detail.push_str(" · ");
                detail.push_str(desc);
            }
            let mut item = row(&platform.name, detail);
            if platform.editable()
                && let Some(guide) = platform.guide()
                && [Op::Start(guide), Op::Poll(guide), Op::Apply(guide)]
                    .into_iter()
                    .all(|op| self.supports(op))
            {
                item = item.child(
                    Button::new(("messaging-guide", index))
                        .small()
                        .ghost()
                        .label(tr("快速设置"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(panel) = &mut this.settings_view.messaging {
                                panel.edit(index, true, window, cx);
                            }
                        })),
                );
            }
            if self.supports(Op::Test) {
                let id = platform.id.clone();
                item = item.child(
                    Button::new(("messaging-test", index))
                        .small()
                        .ghost()
                        .label(tr("测试连接"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.messaging_request(Action::Test(id.clone()), window, cx);
                        })),
                );
            }
            if platform.editable() && self.supports(Op::Save) {
                item = item.child(
                    Button::new(("messaging-edit", index))
                        .small()
                        .ghost()
                        .label(tr("编辑"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(panel) = &mut this.settings_view.messaging {
                                panel.edit(index, false, window, cx);
                            }
                        })),
                );
            }
            body = body.child(item);
        }
        if !catalog.available.is_empty() {
            body = body
                .child(div().pt_2().font_weight(FontWeight::SEMIBOLD).child(tr("可安装的平台")));
        }
        for (index, plugin) in catalog.available.iter().enumerate() {
            let detail = [&plugin.summary, &plugin.disclosure, &plugin.blocked_reason]
                .into_iter()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let mut item = row(&plugin.title, detail);
            if self.supports(Op::Install)
                && plugin.blocked.is_empty()
                && plugin.blocked_reason.is_empty()
            {
                let name = plugin.name.clone();
                item = item.child(
                    Button::new(("messaging-install", index))
                        .small()
                        .label(tr("安装"))
                        .disabled(self.busy())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.messaging_request(Action::Install(name.clone()), window, cx);
                        })),
                );
            }
            body = body.child(item);
        }
        body
    }

    fn submit(&self, label: &'static str, cx: &mut Context<Desktop>) -> Div {
        controls().child(
            Button::new("messaging-submit").small().label(label).disabled(self.busy()).on_click(
                cx.listener(|this, _, window, cx| {
                    let Some(panel) = &mut this.settings_view.messaging else { return };
                    match panel.submission(cx) {
                        Ok(action) => this.messaging_request(action, window, cx),
                        Err(error) => {
                            panel.notice = Some(
                                match error {
                                    Failure::Unchanged => tr("没有需要保存的更改"),
                                    Failure::InvalidUsers => {
                                        tr("请至少填写一个数字形式的 Telegram 用户 ID")
                                    }
                                    _ => tr("请检查输入内容"),
                                }
                                .into(),
                            );
                            panel.detail_scroll.set_offset(Default::default());
                            cx.notify();
                        }
                    }
                }),
            ),
        )
    }

    fn form(&self, mut body: Div, editor: &Editor, cx: &mut Context<Desktop>) -> Div {
        let Some(platform) = self.catalog.as_ref().and_then(|c| c.platforms.get(editor.index))
        else {
            return body;
        };
        let mut title =
            controls().child(div().font_weight(FontWeight::SEMIBOLD).child(platform.name.clone()));
        if let Some(url) = platform.docs_url.as_deref().and_then(api::web_link) {
            title = title.child(
                Button::new("messaging-docs")
                    .small()
                    .ghost()
                    .label(tr("查看文档"))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        body = body.child(title).child(setting_row(
            tr("启用平台"),
            Some(tr("保存后可能需要重启网关才能生效")),
            Switch::new("messaging-enabled")
                .small()
                .checked(editor.enabled)
                .disabled(self.busy())
                .accessibility_label(tr("启用平台"))
                .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                    if let Some(Panel { page: Page::Edit(editor), .. }) =
                        &mut this.settings_view.messaging
                    {
                        editor.enabled = *enabled;
                        cx.notify();
                    }
                })),
        ));
        for advanced in [false, true] {
            if advanced {
                if !platform.env_vars.iter().any(|f| f.advanced && !f.required) {
                    break;
                }
                body = body.child(
                    controls().child(
                        Button::new("messaging-advanced")
                            .small()
                            .ghost()
                            .label(if editor.advanced {
                                tr("收起高级设置")
                            } else {
                                tr("显示高级设置")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(Panel { page: Page::Edit(editor), .. }) =
                                    &mut this.settings_view.messaging
                                {
                                    editor.advanced = !editor.advanced;
                                    cx.notify();
                                }
                            })),
                    ),
                );
                if !editor.advanced {
                    break;
                }
            }
            for (index, field) in platform
                .env_vars
                .iter()
                .enumerate()
                .filter(|(_, f)| (f.advanced && !f.required) == advanced)
            {
                let (input, clear) = &editor.fields[index];
                let mut labels = vec![field.key.as_str()];
                if field.required {
                    labels.push(tr("必填"));
                }
                if field.is_list {
                    labels.push(tr("用逗号分隔"));
                }
                let mut heading =
                    controls().child(div().flex_1().min_w(px(120.)).child(labels.join(" · ")));
                if let Some(url) = field.url.as_deref().and_then(api::web_link) {
                    heading = heading.child(
                        Button::new(("messaging-help", index))
                            .small()
                            .ghost()
                            .label(tr("帮助"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                if field.is_set {
                    heading = heading.child(
                        Button::new(("messaging-clear", index))
                            .small()
                            .ghost()
                            .label(if *clear { tr("撤销清除") } else { tr("清除") })
                            .disabled(self.busy())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Panel { page: Page::Edit(editor), .. }) =
                                    &mut this.settings_view.messaging
                                {
                                    let clear = &mut editor.fields[index].1;
                                    *clear = !*clear;
                                    cx.notify();
                                }
                            })),
                    );
                }
                body = body.child(heading);
                let mut hints = Vec::new();
                for hint in
                    [field.prompt.as_deref(), field.description.as_deref(), field.help.as_deref()]
                        .into_iter()
                        .flatten()
                {
                    if !hint.is_empty() && hint != field.key && !hints.contains(&hint) {
                        hints.push(hint);
                    }
                }
                if !hints.is_empty() {
                    body = body.child(muted(hints.join(" · ")));
                }
                body = if *clear {
                    body.child(muted(tr("保存时将清除该值")))
                } else {
                    body.child(text_field(input).disabled(self.busy()))
                };
            }
        }
        body.child(self.submit(tr("保存"), cx))
    }

    fn setup_view(&self, mut body: Div, setup: &Setup, cx: &mut Context<Desktop>) -> Div {
        body = body.child(div().font_weight(FontWeight::SEMIBOLD).child(setup.name.clone()));
        let telegram = setup.guide == Guide::Telegram;
        if setup.session.is_none() {
            if telegram {
                body = body
                    .child(tr("机器人名称（可选）"))
                    .child(text_field(&setup.bot_name).disabled(self.busy()));
            } else {
                body = body.child(setting_row(
                    tr("自聊模式"),
                    Some(tr("开启后可向自己发消息，关闭时使用机器人模式")),
                    Switch::new("messaging-self-chat")
                        .small()
                        .checked(setup.self_chat)
                        .disabled(self.busy())
                        .accessibility_label(tr("自聊模式"))
                        .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                            if let Some(Panel { page: Page::Setup(setup), .. }) =
                                &mut this.settings_view.messaging
                            {
                                setup.self_chat = *enabled;
                                cx.notify();
                            }
                        })),
                ));
            }
            return body.child(self.submit(tr("开始配对"), cx));
        }
        if let Some((account, users)) = &setup.ready {
            body = body.child(tr("配对成功"));
            if !account.is_empty() {
                body = body.child(account.clone());
            }
            return body
                .child(if telegram {
                    tr("允许的 Telegram 用户 ID（用逗号分隔）")
                } else {
                    tr("允许的 WhatsApp 号码（可选，用逗号分隔）")
                })
                .child(text_field(users).disabled(self.busy()))
                .child(muted(if telegram {
                    tr("应用后将替换机器人令牌和允许的用户列表，并尝试重启网关")
                } else if setup.self_chat {
                    tr("留空则仅允许当前账号。应用后将尝试重启网关")
                } else {
                    tr("留空则保留原有用户列表。应用后将尝试重启网关")
                }))
                .child(self.submit(tr("应用并启用"), cx));
        }
        body = body.child(if telegram {
            tr("请在 Telegram 中打开链接或扫码，按提示完成设置")
        } else if setup.qr.is_none() {
            tr("正在等待 WhatsApp 二维码…")
        } else {
            tr("请在手机 WhatsApp 的“已关联设备”中扫描二维码")
        });
        if let Some((_, texture)) = &setup.qr {
            body = body.child(img(texture.pixels.clone()).size(px(qr::PIXELS as f32)).flex_none());
        }
        if let Some(link) = &setup.link {
            let open = link.clone();
            let copy = link.clone();
            body = body.child(
                controls()
                    .child(
                        Button::new("messaging-open")
                            .small()
                            .label(tr("打开 Telegram"))
                            .on_click(move |_, _, cx| cx.open_url(&open)),
                    )
                    .child(
                        Button::new("messaging-copy")
                            .small()
                            .ghost()
                            .label(tr("复制链接"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            }),
                    ),
            );
        }
        body
    }
}
