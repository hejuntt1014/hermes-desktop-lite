use gpui::{Context, Div, FontWeight, div, prelude::*, px};
use gpui_component::{Disableable, Sizable, button::{Button, ButtonVariants}};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Call, Desktop, rpc_error, settings_view::SettingsPage};
use crate::{i18n::text as tr, theme::{ink, rgb}};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Status,
    Reload,
}

#[derive(Deserialize)]
struct Server {
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    needs_auth: bool,
    #[serde(default)]
    tools: usize,
}

impl Server {
    fn label(&self) -> String {
        if self.needs_auth {
            return tr("需要登录").into();
        }
        match self.status.as_str() {
            "connected" => crate::i18n::format_text!("已连接 · {} 个工具", "Connected · {} tools", self.tools),
            "disabled" => tr("已禁用").into(),
            "connecting" => tr("连接中").into(),
            "failed" => tr("连接失败").into(),
            "lazy" => tr("按需连接").into(),
            "configured" => tr("已配置").into(),
            _ => tr("状态未知").into(),
        }
    }
}

#[derive(Default)]
pub(super) struct Panel {
    scope: Option<(String, String)>,
    request: u64,
    busy: Option<Action>,
    servers: Option<Vec<Server>>,
    unavailable: bool,
    reload_unavailable: bool,
    confirm_reload: bool,
    notice: Option<String>,
}

impl Desktop {
    pub(super) fn sync_mcp_scope(&mut self, cx: &mut Context<Self>) {
        let visible = self.settings_open && self.settings_view.page == SettingsPage::Mcp;
        let scope = (visible && self.out.is_some()).then(|| {
            (self.settings.workspace_key().to_owned(), self.active_profile().to_owned())
        });
        if self.settings_view.mcp.scope == scope {
            return;
        }
        let request = self.settings_view.mcp.request.wrapping_add(1);
        self.settings_view.mcp = Panel { request, scope, ..Default::default() };
        self.mcp_request(Action::Status, cx);
    }

    fn mcp_request(&mut self, action: Action, cx: &mut Context<Self>) {
        let panel = &mut self.settings_view.mcp;
        let Some((_, profile)) = panel.scope.as_ref() else { return };
        if panel.busy.is_some() {
            return;
        }
        let mut params = json!({"profile":profile});
        let method = match action {
            Action::Status => "mcp.servers.status",
            Action::Reload => {
                if !panel.confirm_reload {
                    panel.confirm_reload = true;
                    cx.notify();
                    return;
                }
                params["confirm"] = json!(true);
                if let Some(session) = self.selected.as_ref().and_then(|key| self.sessions.get(key))
                    && session.attached && !session.runtime.is_empty()
                    && session.profile.as_str() == profile
                {
                    params["session_id"] = json!(session.runtime);
                }
                "reload.mcp"
            }
        };
        panel.confirm_reload = false;
        panel.request = panel.request.wrapping_add(1);
        panel.busy = Some(action);
        let request = panel.request;
        if !self.call(method, params, Call::Mcp(request, action)) {
            self.mcp_lost(request);
        }
    }

    pub(super) fn mcp_lost(&mut self, request: u64) {
        let panel = &mut self.settings_view.mcp;
        if request == panel.request {
            panel.busy = None;
            panel.notice = Some(tr("未收到网关响应，请刷新").into());
        }
    }

    pub(super) fn mcp_reply(
        &mut self, request: u64, action: Action, result: &Value, error: Option<&Value>,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.settings_view.mcp;
        if request != panel.request {
            return;
        }
        panel.busy = None;
        if let Some(error) = error {
            if error["code"].as_i64() == Some(-32601) {
                match action {
                    Action::Status => panel.unavailable = true,
                    Action::Reload => panel.reload_unavailable = true,
                }
                panel.notice = Some(tr("当前网关不支持此操作").into());
            } else {
                panel.notice = Some(rpc_error(error));
            }
            return;
        }
        match action {
            Action::Status => match serde_json::from_value(result["servers"].clone()) {
                Ok(rows) => panel.servers = Some(rows),
                Err(_) => panel.notice = Some(tr("网关返回的 MCP 状态无法读取").into()),
            },
            Action::Reload => {
                let unavailable = result["unavailable"].as_array().into_iter().flatten()
                    .filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
                panel.notice = Some(if !unavailable.is_empty() {
                    crate::i18n::format_text!("未连接：{unavailable}", "Unavailable: {unavailable}")
                } else if result["session"] == "busy" {
                    tr("当前会话正在运行，可在结束后重新连接").into()
                } else if result["status"] == "reloaded" {
                    tr("MCP 连接已刷新").into()
                } else {
                    tr("请查看服务连接状态").into()
                });
                self.mcp_request(Action::Status, cx);
            }
        }
    }

    pub(super) fn mcp_preferences(&self, cx: &mut Context<Self>) -> Div {
        let panel = &self.settings_view.mcp;
        let mut body = div().flex().flex_col().gap_2().text_size(px(12.));
        let Some((_, profile)) = &panel.scope else {
            return body.child(tr("网关未连接"));
        };
        body = body.child(div().flex().items_center().gap_2()
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD)
                .child(format!("MCP · {}", if profile.is_empty() { "default" } else { profile })))
            .child(Button::new("mcp-refresh").small().ghost().label(tr("刷新"))
                .disabled(panel.busy.is_some() || panel.unavailable)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_view.mcp.notice = None;
                    this.mcp_request(Action::Status, cx);
                    cx.notify();
                }))));
        if let Some(servers) = &panel.servers {
            if servers.is_empty() {
                body = body.child(tr("当前档案没有 MCP 服务"));
            }
            for server in servers {
                body = body.child(div().flex().gap_2().items_center().min_h(px(34.))
                    .border_b_1().border_color(rgb(0xecf0f5))
                    .child(div().flex_1().child(server.name.clone()))
                    .child(div().text_color(ink(0x52647b)).child(server.label())));
            }
            if servers.iter().any(|server| server.status != "disabled") && !panel.reload_unavailable {
                body = body.child(div().flex().gap_2()
                    .child(Button::new("mcp-reconnect").small().label(if panel.confirm_reload {
                        tr("确认重连此档案的 MCP 服务")
                    } else { tr("重新连接全部") }).disabled(panel.busy.is_some())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_view.mcp.notice = None;
                        this.mcp_request(Action::Reload, cx);
                        cx.notify();
                    })))
                    .when(panel.confirm_reload, |row| row.child(Button::new("mcp-cancel").small().ghost()
                        .label(tr("取消")).on_click(cx.listener(|this, _, _, cx| {
                            this.settings_view.mcp.confirm_reload = false;
                            cx.notify();
                        })))));
            }
        }
        if let Some(action) = panel.busy {
            body = body.child(match action {
                Action::Status => tr("正在读取连接状态…"),
                Action::Reload => tr("正在重新连接…"),
            });
        }
        if let Some(notice) = &panel.notice {
            body = body.child(notice.clone());
        }
        body
    }
}
