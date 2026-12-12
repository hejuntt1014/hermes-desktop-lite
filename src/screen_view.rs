//! Screen section in the agent panel and its compact group overview entry.
use super::*;
use crate::app::{
    agents::Member,
    screen::{Op, Screen, Status, Sudo, Viewer},
    view::text_field,
};
use gpui_component::tooltip::Tooltip;

fn status_label(screen: &Screen, status: &Status) -> &'static str {
    if screen.busy(Op::Install) {
        tr("正在安装…")
    } else if screen.busy(Op::Start) {
        tr("正在启动…")
    } else if status.running {
        if status.human() {
            tr("用户正在控制，预览已暂停")
        } else {
            tr("运行中 · 智能体控制")
        }
    } else if !status.installed {
        tr("未安装桌面运行环境")
    } else {
        tr("已停止")
    }
}

impl Desktop {
    pub(super) fn screen_pane(
        &self,
        agent: &Agent,
        viewer: &Viewer,
        cx: &mut Context<Self>,
    ) -> Div {
        let profile = agent.name.clone();
        let mut header = div()
            .h(px(43.))
            .px_3()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xfafbfd))
            .child(svg_symbol(icons::DESKTOP, 15., MUTED))
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .truncate()
                    .child(format!("{} · {}", agent.title, tr("屏幕"))),
            );
        let screens = &self.agents.screens;
        if let Viewer::Live { surface, control } = viewer
            && let Some(screen) = screens.get(&profile)
            && let Some(status) = &screen.status
        {
            let op = control.action(status);
            let (mode, label) = if op == Op::Release {
                (tr("你正在控制"), tr("交还给智能体"))
            } else {
                (tr("仅观看"), tr("接管屏幕"))
            };
            header = header.child(quiet(mode).flex_none()).child(div().flex_1());
            if screens.supports(op) && screens.supports(Op::Release) {
                let enabled = surface.read(cx).ready() && screens.can_request(screen, op);
                let target = surface.entity_id();
                let name = profile.clone();
                header = header.child(action_button("screen-control", label, enabled).on_click(
                    cx.listener(move |this, _, window, cx| {
                        if enabled {
                            this.change_screen_control(&name, target, op, window, cx);
                        }
                    }),
                ));
            }
        } else {
            header = header.child(div().flex_1());
        }
        header = header
            .child(control("screen-back", tr("返回")).on_click(
                cx.listener(move |this, _, window, cx| this.close_screen(&profile, window, cx)),
            ))
            .child(
                icon_button("screen-close", icons::TAB_CLOSE, tr("关闭"))
                    .on_click(cx.listener(|this, _, window, cx| this.close_agents(window, cx))),
            );
        let body = div().flex_1().min_h_0().overflow_hidden();
        let body =
            match viewer {
                Viewer::Connecting(_, attempts) => body.child(empty_state(
                    icons::DESKTOP,
                    if *attempts == 0 {
                        tr("正在连接")
                    } else {
                        tr("其他用户已接管屏幕，正在重新连接…")
                    },
                )),
                Viewer::Live { surface, control } => body
                    .flex()
                    .flex_col()
                    .children(control.error.clone().map(error_note))
                    .child(div().flex_1().min_h_0().child(surface.clone())),
                Viewer::Failed(error) => {
                    let profile = agent.name.clone();
                    body.flex()
                        .flex_col()
                        .gap_2()
                        .items_center()
                        .justify_center()
                        .child(error_note(error.clone()))
                        .child(action_button("screen-retry", tr("重试"), true).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.screen_call(&profile, Op::Observe);
                                cx.notify();
                            }),
                        ))
                }
            };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
    }

    pub(super) fn agent_screen(&self, profile: &str, cx: &mut Context<Self>) -> Option<Div> {
        let screens = &self.agents.screens;
        let screen = screens.get(profile)?;
        let Some(status) = &screen.status else {
            return screen
                .error
                .as_ref()
                .map(|error| section(tr("屏幕"), error_note(error.clone())));
        };
        if !status.supported {
            return None;
        }
        let mut body = div().flex().flex_col().gap_2();
        let mut header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(svg_symbol(icons::DESKTOP, 14., MUTED))
            .child(quiet(status_label(screen, status)).flex_1());
        if let Some(op) = status.action().filter(|op| screens.supports(*op)) {
            let enabled = !self.agents.panel.busy && screens.can_request(screen, op);
            let name = profile.to_owned();
            let label = match op {
                Op::Install => tr("安装依赖"),
                Op::Observe => tr("查看屏幕"),
                _ => tr("启动"),
            };
            header = header.child(action_button("screen-action", label, enabled).on_click(
                cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.screen_call(&name, op);
                        cx.notify();
                    }
                }),
            ));
        }
        body = body.child(header);
        if let Some((image, _)) = &screen.preview {
            body = body.child(
                img(image.clone())
                    .w_full()
                    .h(px(192.))
                    .object_fit(ObjectFit::Contain),
            );
        } else if let Some(blocker) = &status.blocker {
            body = body.child(quiet(blocker.clone()));
        } else if !status.installed && screens.supports(Op::Install) {
            if let Some(command) = status
                .install_command
                .as_ref()
                .filter(|_| status.action() == Some(Op::Install))
            {
                body = body
                    .child(quiet(tr(
                        "将在网关主机上运行以下命令，可能需要 sudo 密码。",
                    )))
                    .child(
                        quiet(command.clone())
                            .p_2()
                            .rounded(px(4.))
                            .bg(rgb(SELECTED))
                            .text_color(ink(SECONDARY)),
                    );
            } else {
                body = body.child(quiet(tr("请在网关上手动安装桌面运行环境。")));
            }
        }
        if !screen.log.is_empty() {
            body = body.child(quiet(tr("安装日志"))).child(
                div()
                    .id("screen-install-log")
                    .max_h(px(152.))
                    .overflow_y_scroll()
                    .track_scroll(&screen.scroll)
                    .rounded(px(4.))
                    .bg(rgb(SELECTED))
                    .p_2()
                    .child(
                        quiet(
                            screen
                                .log
                                .iter()
                                .map(String::as_str)
                                .collect::<Vec<_>>()
                                .join("\n"),
                        )
                        .text_color(ink(SECONDARY)),
                    ),
            );
        }
        Some(
            section(
                tr("屏幕"),
                body.children(screen.error.clone().map(error_note)),
            )
            .flex_none(),
        )
    }

    pub(super) fn member_screen(
        &self,
        member: &Member,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !member.local_screen() {
            return None;
        }
        let screen = self.agents.screens.get(&member.profile)?;
        let status = screen.status.as_ref().filter(|s| s.supported)?;
        let profile = member.profile.clone();
        let label = format!("{} · {}", tr("屏幕"), status_label(screen, status));
        let button = div()
            .id(SharedString::from(format!(
                "member-screen-{}",
                member.member_id
            )))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|b| b.bg(rgb(SELECTED)))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_agents(Selection::Agent(profile.clone()), window, cx);
            }));
        Some(if let Some((image, _)) = &screen.preview {
            button.child(
                img(image.clone())
                    .w(px(56.))
                    .h(px(35.))
                    .object_fit(ObjectFit::Contain),
            )
        } else {
            button.size(px(22.)).child(svg_symbol(
                icons::DESKTOP,
                14.,
                if status.running { ACCENT } else { MUTED },
            ))
        })
    }

    pub(in crate::app) fn screen_sudo_body(&self, prompt: &Sudo, cx: &mut Context<Self>) -> Div {
        let enabled = !prompt.field.read(cx).value().is_empty();
        let host = self
            .gateway
            .as_ref()
            .map(|g| g.url.origin().ascii_serialization())
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(quiet(format!("{} · {}", host, prompt.profile)))
            .child(quiet(tr(
                "请输入网关主机的 sudo 密码以继续安装。密码将发送到该网关。",
            )))
            .child(text_field(&prompt.field))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .child(
                        control("screen-sudo-cancel", tr("取消")).on_click(cx.listener(
                            |this, _, window, cx| this.answer_screen_sudo(false, window, cx),
                        )),
                    )
                    .child(
                        primary("screen-sudo-submit", tr("继续安装"), enabled).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.answer_screen_sudo(true, window, cx)
                            }),
                        ),
                    ),
            )
    }
}
