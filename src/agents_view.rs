//! Agents in the sidebar, and the agents panel: the roster, an agent's page,
//! the agent editor, group chats and the new-group form.

use crate::theme::{ink, rgb, rgba};

use crate::i18n::text as tr;

use gpui::{
    Context, Div, IntoElement, ObjectFit, SharedString, Stateful, Window, div, img, prelude::*, px,
};

use crate::app::agents::{
    Agent, COLORS, Line, MAX_MEMBERS, MIN_MEMBERS, Room, Selection, handle, hermes_taken, replying,
};

use super::{
    ACCENT, DANGER, Desktop, INK, LINE, MUTED, SECONDARY, SELECTED, SURFACE,
    USER_MESSAGE_BACKGROUND, USER_MESSAGE_BORDER, control, icon_button, icons, panel, primary,
    svg_symbol,
};

const SIDEBAR_AGENTS: usize = 6;
const SIDEBAR_ROOMS: usize = 3;

impl Desktop {
    /// A round picture of the agent, or its initial on its colour.
    fn agent_avatar(&self, agent: &Agent, size: f32) -> Div {
        let base = div()
            .size(px(size))
            .flex_none()
            .rounded_full()
            .overflow_hidden();
        match self.agents.avatars.get(&agent.name) {
            Some(image) => base.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover)),
            None => base
                .bg(gpui::rgb(agent.swatch()))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px((size * 0.46).round()))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(gpui::rgb(0xffffff))
                .child(agent.initial()),
        }
    }

    fn member_avatar(&self, profile: &str, size: f32) -> Div {
        match self.agents.agent(profile) {
            Some(agent) => self.agent_avatar(agent, size),
            None => div()
                .size(px(size))
                .flex_none()
                .rounded_full()
                .bg(rgb(0xd5dbe5)),
        }
    }

    pub(super) fn agents_sidebar(&self, cx: &mut Context<Self>) -> Div {
        if self.out.is_none() && self.agents.roster.is_empty() {
            return div();
        }
        let expanded = self.agents_expanded();
        let mut section = div().flex_none().px_2().pt_1().child(
            div()
                .id("agents-disclosure")
                .flex()
                .h(px(29.))
                .px_2()
                .items_center()
                .gap_2()
                .rounded(px(4.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(ink(ACCENT))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(super::sidebar_view::SIDEBAR_HOVER)))
                .child(svg_symbol(icons::ROBOT, 13., ACCENT))
                .child(div().flex_1().child(tr("智能体")))
                .child(
                    icon_button("agents-new", icons::PLUS, tr("新建智能体"))
                        .size(px(21.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_agents(Selection::NewAgent, window, cx);
                        })),
                )
                .child(svg_symbol(
                    if expanded {
                        icons::CHEVRON_DOWN
                    } else {
                        icons::CHEVRON_RIGHT
                    },
                    12.,
                    MUTED,
                ))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_agents_sidebar(cx))),
        );
        if !expanded {
            return section;
        }
        let listed = self.agents.listed();
        let current = self.current_bot_chat();
        section = section.children(listed.iter().take(SIDEBAR_AGENTS).map(|agent| {
            let name = agent.name.clone();
            let selected = current.as_deref() == Some(agent.name.as_str());
            div()
                .id(SharedString::from(format!("agent-row-{}", agent.name)))
                .flex()
                .flex_none()
                .h(px(28.))
                .items_center()
                .gap_2()
                .px_2()
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .when(selected, |row| row.bg(rgb(SELECTED)))
                .hover(|style| {
                    style.bg(rgb(if selected {
                        SELECTED
                    } else {
                        super::sidebar_view::SIDEBAR_HOVER
                    }))
                })
                .child(self.agent_avatar(agent, 18.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(ink(SECONDARY))
                        .child(agent.title.clone()),
                )
                .children((agent.working || self.agent_opening(&agent.name)).then(|| {
                    div()
                        .size(px(6.))
                        .mr(px(3.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(ACCENT))
                }))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_bot_chat(&name, window, cx)),
                )
        }));
        if self.agents.groups_capable == Some(true) {
            section = section.children(self.agents.rooms.iter().take(SIDEBAR_ROOMS).map(|room| {
                let id = room.id.clone();
                div()
                    .id(SharedString::from(format!("room-row-{}", room.id)))
                    .flex()
                    .flex_none()
                    .h(px(28.))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .rounded(px(4.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(super::sidebar_view::SIDEBAR_HOVER)))
                    .child(
                        div()
                            .size(px(18.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(svg_symbol(icons::DISCUSSION, 13., MUTED)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(ink(SECONDARY))
                            .child(room.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.5))
                            .text_color(ink(MUTED))
                            .child(room.members.len().to_string()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_agents(Selection::Room(id.clone()), window, cx)
                    }))
            }));
        }
        if listed.is_empty() {
            section = section.child(div().px_2().py_1().child(quiet(self.agents_status())));
        }
        section.child(
            div().flex().justify_end().pr_1().child(
                icon_button("agents-all", icons::ELLIPSIS, tr("管理智能体和群聊"))
                    .size(px(23.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_agents(Selection::None, window, cx)
                    })),
            ),
        )
    }

    fn agents_status(&self) -> &'static str {
        if self.out.is_none() {
            tr("网关未连接")
        } else if self.agents.failed {
            tr("智能体读取失败")
        } else if self.agents.ready {
            tr("还没有智能体，点 + 新建一个")
        } else {
            tr("正在读取智能体…")
        }
    }

    pub(super) fn agents_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.agents.panel.open {
            return None;
        }
        let width = (window.viewport_size().width - px(32.)).min(px(820.));
        let height = (window.viewport_size().height - px(104.)).min(px(600.));
        let panel_state = &self.agents.panel;
        let content = match &panel_state.selection {
            _ if panel_state.agent_form.is_some() => self.agent_form_view(cx),
            Selection::NewRoom if panel_state.room_form.is_some() => self.room_form_view(cx),
            Selection::Agent(name) => match self.agents.agent(name) {
                Some(agent) => self.agent_page(agent, cx),
                None => empty_state(icons::ROBOT, self.agents_status()),
            },
            Selection::Room(id) => match self.agents.room(id) {
                Some(room) => self.room_view(room, cx),
                None => empty_state(icons::DISCUSSION, tr("正在读取群聊…")),
            },
            _ => empty_state(
                icons::ROBOT,
                if self.agents.roster.is_empty() {
                    self.agents_status()
                } else {
                    tr("选择一个智能体或群聊")
                },
            ),
        };
        Some(
            div()
                .id("agents-backdrop")
                .absolute()
                .left_0()
                .right_0()
                .top(px(34.))
                .bottom(px(23.))
                .occlude()
                .bg(rgba(0x28374d3d))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, window, cx| this.close_agents(window, cx)))
                .child(
                    panel()
                        .id("agents-overlay")
                        .w(width)
                        .h(height)
                        .shadow_lg()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .h(px(43.))
                                .px_3()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_2()
                                .border_b_1()
                                .border_color(rgb(LINE))
                                .bg(rgb(0xfafbfd))
                                .child(svg_symbol(icons::ROBOT, 15., MUTED))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(tr("智能体和群聊")),
                                )
                                .child(div().flex_1())
                                .child(
                                    icon_button("reload-agents", icons::REFRESH, tr("刷新"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.load_agents(cx);
                                            if let Selection::Room(id) =
                                                this.agents.panel.selection.clone()
                                            {
                                                this.fetch_room_log(&id);
                                            }
                                        })),
                                )
                                .child(
                                    icon_button("close-agents", icons::TAB_CLOSE, tr("关闭"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_agents(window, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_h_0()
                                .child(self.agents_list(width, cx))
                                .child(div().flex_1().min_w_0().min_h_0().child(content)),
                        ),
                ),
        )
    }

    fn agents_list(&self, width: gpui::Pixels, cx: &mut Context<Self>) -> Div {
        let selection = &self.agents.panel.selection;
        let mut agents: Vec<&Agent> = self.agents.listed();
        let hidden: Vec<&Agent> = self
            .agents
            .roster
            .iter()
            .filter(|agent| agent.enlisted && agent.hidden)
            .collect();
        let others: Vec<&Agent> = self
            .agents
            .roster
            .iter()
            .filter(|agent| !agent.enlisted)
            .collect();
        agents.extend(hidden);
        let available = self.out.is_some();
        let groups = self.agents.groups_capable;
        div()
            .w((width * 0.33).min(px(240.)))
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xfafbfd))
            .child(
                div()
                    .id("agents-roster")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(list_heading(tr("智能体")))
                    .children(
                        agents
                            .is_empty()
                            .then(|| quiet(self.agents_status()).px_2()),
                    )
                    .children(agents.into_iter().map(|agent| {
                        let selected = selection == &Selection::Agent(agent.name.clone());
                        self.roster_row(agent, selected, cx)
                    }))
                    .children((!others.is_empty()).then(|| list_heading(tr("其他档案"))))
                    .children(others.into_iter().map(|agent| {
                        let selected = selection == &Selection::Agent(agent.name.clone());
                        self.roster_row(agent, selected, cx)
                    }))
                    .child(list_heading(tr("群聊")))
                    .children(match groups {
                        Some(false) => Some(quiet(tr("这个网关不支持群聊")).px_2()),
                        None => Some(quiet(tr("正在检查群聊…")).px_2()),
                        Some(true) if self.agents.rooms.is_empty() => {
                            Some(quiet(tr("还没有群聊")).px_2())
                        }
                        _ => None,
                    })
                    .children(self.agents.rooms.iter().map(|room| {
                        let id = room.id.clone();
                        let selected = selection == &Selection::Room(room.id.clone());
                        div()
                            .id(SharedString::from(format!("room-list-{}", room.id)))
                            .flex()
                            .flex_none()
                            .h(px(34.))
                            .items_center()
                            .gap_2()
                            .px_2()
                            .rounded(px(4.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(rgb(SELECTED)))
                            .hover(|style| {
                                style.bg(rgb(if selected { SELECTED } else { 0xf1f4f9 }))
                            })
                            .child(
                                div()
                                    .size(px(22.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(svg_symbol(icons::DISCUSSION, 14., MUTED)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(ink(SECONDARY))
                                    .child(room.name.clone()),
                            )
                            .child(div().flex().flex_none().children(
                                room.members.iter().take(4).map(|member| {
                                    self.member_avatar(&member.profile, 14.).ml(px(-3.))
                                }),
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_room(&id, window, cx)
                            }))
                    })),
            )
            .child(
                div()
                    .p_2()
                    .flex_none()
                    .flex()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        action_button("agent-create", tr("新建智能体"), available)
                            .flex_1()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if available {
                                    this.start_agent_form(None, window, cx)
                                }
                            })),
                    )
                    .child({
                        let enabled = available && groups == Some(true);
                        action_button("room-create", tr("新建群聊"), enabled)
                            .flex_1()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if enabled {
                                    this.start_room_form(window, cx)
                                }
                            }))
                    }),
            )
    }

    fn roster_row(&self, agent: &Agent, selected: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let name = agent.name.clone();
        div()
            .id(SharedString::from(format!("agent-list-{}", agent.name)))
            .flex()
            .flex_none()
            .h(px(34.))
            .items_center()
            .gap_2()
            .px_2()
            .rounded(px(4.))
            .text_size(px(12.))
            .cursor_pointer()
            .when(selected, |row| row.bg(rgb(SELECTED)))
            .hover(|style| style.bg(rgb(if selected { SELECTED } else { 0xf1f4f9 })))
            .when(!agent.enlisted || agent.hidden, |row| row.opacity(0.62))
            .child(self.agent_avatar(agent, 22.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_color(ink(INK))
                            .child(agent.title.clone()),
                    )
                    .children((agent.title != agent.name).then(|| {
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(ink(MUTED))
                            .child(agent.name.clone())
                    })),
            )
            .children(agent.working.then(|| {
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(ACCENT))
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.select_agent(&name, cx)))
    }

    fn agent_page(&self, agent: &Agent, cx: &mut Context<Self>) -> Div {
        let available = self.out.is_some() && !self.agents.panel.busy;
        let name = agent.name.clone();
        let taken = hermes_taken(&self.agents.roster);
        let opening = self.agent_opening(&agent.name);
        let routines = self.agents.routines.get(&agent.name);
        let mut subtitle = format!("@{}", handle(&agent.name, taken));
        if agent.title != agent.name {
            subtitle.push_str(&format!(" · {}", agent.name));
        }
        if !agent.model.is_empty() {
            subtitle.push_str(&format!(" · {}", agent.model));
        }
        let open_name = name.clone();
        let edit_name = name.clone();
        let avatar_name = name.clone();
        let clear_name = name.clone();
        let hide_name = name.clone();
        let routine_name = name.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("agent-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(self.agent_avatar(agent, 56.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(17.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(ink(INK))
                                            .child(agent.title.clone()),
                                    )
                                    .child(quiet(subtitle))
                                    .children(agent.working.then(|| {
                                        quiet(tr("正在工作")).text_color(ink(ACCENT))
                                    })),
                            ),
                    )
                    .children((!agent.description.is_empty()).then(|| {
                        div()
                            .text_size(px(12.5))
                            .line_height(px(19.))
                            .text_color(ink(SECONDARY))
                            .child(agent.description.clone())
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                primary(
                                    "agent-open-chat",
                                    if opening {
                                        tr("正在打开…")
                                    } else {
                                        tr("打开 Bot Chat")
                                    },
                                    available && !opening,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.out.is_some() {
                                        this.open_bot_chat(&open_name, window, cx)
                                    }
                                })),
                            )
                            .child(
                                action_button("agent-edit", tr("编辑"), available).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        if available {
                                            this.start_agent_form(
                                                Some(edit_name.clone()),
                                                window,
                                                cx,
                                            )
                                        }
                                    }),
                                ),
                            )
                            .child(
                                action_button(
                                    "agent-avatar",
                                    if agent.has_avatar {
                                        tr("换头像")
                                    } else {
                                        tr("设置头像")
                                    },
                                    available,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if available {
                                            this.choose_agent_avatar(&avatar_name, cx)
                                        }
                                    },
                                )),
                            )
                            .children(agent.has_avatar.then(|| {
                                action_button("agent-avatar-clear", tr("移除头像"), available)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if available {
                                            this.clear_agent_avatar(&clear_name, cx)
                                        }
                                    }))
                            }))
                            .child(if agent.enlisted {
                                let hidden = agent.hidden;
                                action_button(
                                    "agent-hide",
                                    if hidden {
                                        tr("在侧栏显示")
                                    } else {
                                        tr("从侧栏隐藏")
                                    },
                                    available,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if available {
                                        this.set_agent_hidden(&hide_name, !hidden, cx)
                                    }
                                }))
                            } else {
                                action_button("agent-enlist", tr("加入智能体"), available).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if available {
                                            this.enlist_agent(&hide_name, cx)
                                        }
                                    }),
                                )
                            }),
                    )
                    .children((!agent.enlisted).then(|| {
                        quiet(tr(
                            "这个档案还不是智能体。加入后它会出现在侧栏，也能被别的智能体用 @ 叫到。",
                        ))
                    }))
                    .children((!agent.preview.is_empty()).then(|| {
                        section(
                            tr("Bot Chat 最近一条"),
                            div()
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(ink(SECONDARY))
                                .line_clamp(3)
                                .child(agent.preview.clone()),
                        )
                    }))
                    .child(section(
                        tr("例行任务"),
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(routines.into_iter().flatten().map(|routine| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(12.))
                                    .child(div().size(px(5.)).flex_none().rounded_full().bg(rgb(
                                        if routine.enabled { ACCENT } else { 0xb7bfcc },
                                    )))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(ink(SECONDARY))
                                            .child(routine.title.clone()),
                                    )
                                    .child(quiet(if routine.enabled {
                                        routine.schedule.clone()
                                    } else {
                                        tr("已暂停").to_owned()
                                    }))
                            }))
                            .children(routines.is_none_or(Vec::is_empty).then(|| {
                                quiet(if routines.is_none() {
                                    tr("正在读取例行任务…")
                                } else {
                                    tr("还没有例行任务。可以让它定时做事，比如每天早上汇总一次。")
                                })
                            }))
                            .child(
                                div().pt_1().flex().child(
                                    action_button("agent-routines", tr("管理例行任务"), available)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if available {
                                                this.open_agent_routines(&routine_name, window, cx)
                                            }
                                        })),
                                ),
                            ),
                    )),
            )
            .children(self.agents.panel.error.clone().map(|error| error_note(error).mx_3().mb_2()))
    }

    fn agent_form_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(form) = self.agents.panel.agent_form.as_ref() else {
            return div();
        };
        let busy = self.agents.panel.busy;
        let available = self.out.is_some() && !busy;
        let creating = form.editing.is_none();
        let chosen = form.color;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("agent-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if creating {
                                tr("新建智能体")
                            } else {
                                tr("编辑智能体")
                            }),
                    )
                    .children(creating.then(|| {
                        field(
                            tr("档案名"),
                            super::text_field(&form.name).disabled(!available),
                        )
                    }))
                    .child(field(
                        tr("显示名"),
                        super::text_field(&form.title).disabled(!available),
                    ))
                    .child(field(
                        tr("介绍"),
                        super::text_area(&form.description)
                            .h(px(84.))
                            .disabled(!available),
                    ))
                    .child(field(
                        tr("颜色"),
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(swatch("agent-color-auto", None, chosen.is_none(), cx))
                            .children(COLORS.iter().enumerate().map(|(index, color)| {
                                swatch(
                                    SharedString::from(format!("agent-color-{index}")),
                                    Some(*color),
                                    chosen == Some(*color),
                                    cx,
                                )
                            })),
                    ))
                    .children(creating.then(|| {
                        let on = form.clone_default;
                        div()
                            .id("agent-clone")
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(ink(SECONDARY))
                            .child(check_box(on))
                            .child(tr("复制默认档案的模型、技能和设置"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(form) = this.agents.panel.agent_form.as_mut() {
                                    form.clone_default = !form.clone_default;
                                    cx.notify();
                                }
                            }))
                    }))
                    .children(creating.then(|| {
                        quiet(tr(
                            "每个智能体是网关上的一个独立档案，有自己的记忆和 Bot Chat。",
                        ))
                    })),
            )
            .children(
                self.agents
                    .panel
                    .error
                    .clone()
                    .map(|error| error_note(error).mx_3().mb_2()),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        action_button("agent-form-cancel", tr("取消"), !busy).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if !busy {
                                    this.agents.panel.agent_form = None;
                                    this.agents.panel.error = None;
                                    if this.agents.panel.selection == Selection::NewAgent {
                                        this.agents.panel.selection = Selection::None;
                                    }
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        primary(
                            "agent-form-save",
                            if creating { tr("创建") } else { tr("保存") },
                            available,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if available {
                                this.submit_agent_form(cx)
                            }
                        })),
                    ),
            )
    }

    fn room_form_view(&self, cx: &mut Context<Self>) -> Div {
        let Some(form) = self.agents.panel.room_form.as_ref() else {
            return div();
        };
        let busy = self.agents.panel.busy;
        let count = form.picked.len();
        let ready = self.out.is_some() && !busy && (MIN_MEMBERS..=MAX_MEMBERS).contains(&count);
        let candidates: Vec<&Agent> = self
            .agents
            .roster
            .iter()
            .filter(|agent| self.seatable(&agent.name))
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("room-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(tr("新建群聊")),
                    )
                    .child(field(tr("名字"), super::text_field(&form.name).disabled(busy)))
                    .child(field(
                        tr("成员"),
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(candidates.iter().map(|agent| {
                                let picked = form.picked.contains(&agent.name);
                                let full = !picked && count >= MAX_MEMBERS;
                                let name = agent.name.clone();
                                div()
                                    .id(SharedString::from(format!("room-pick-{}", agent.name)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .h(px(34.))
                                    .px_2()
                                    .rounded(px(5.))
                                    .text_size(px(12.))
                                    .cursor_pointer()
                                    .when(picked, |row| row.bg(rgb(SELECTED)))
                                    .when(full, |row| row.opacity(0.5).cursor_default())
                                    .hover(|style| style.bg(rgb(SELECTED)))
                                    .child(check_box(picked))
                                    .child(self.agent_avatar(agent, 22.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(ink(INK))
                                            .child(agent.title.clone()),
                                    )
                                    .child(quiet(agent.model.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_room_member(&name, cx)
                                    }))
                            }))
                            .children(candidates.is_empty().then(|| {
                                quiet(if self.agents.groups_driver {
                                    tr("这个网关没有可以入群的档案")
                                } else {
                                    tr("网关的群聊服务没有运行，暂时不能建群")
                                })
                            })),
                    ))
                    .child(quiet(crate::i18n::format_text!(
                        "已选 {count} 个，群聊需要 {MIN_MEMBERS} 到 {MAX_MEMBERS} 个成员。发消息时用 @ 点名，没点名就由网关安排谁来回答。",
                        "{count} picked. A group needs {MIN_MEMBERS} to {MAX_MEMBERS} members. Tag one with @ when you write; otherwise the gateway picks who answers."
                    ))),
            )
            .children(self.agents.panel.error.clone().map(|error| error_note(error).mx_3().mb_2()))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(action_button("room-form-cancel", tr("取消"), !busy).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if !busy {
                                this.agents.panel.room_form = None;
                                this.agents.panel.selection = Selection::None;
                                this.agents.panel.error = None;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(primary("room-form-save", tr("创建群聊"), ready).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if ready {
                                this.submit_room_form(cx)
                            }
                        }),
                    )),
            )
    }

    fn room_view(&self, room: &Room, cx: &mut Context<Self>) -> Div {
        let feed = self.agents.feeds.get(&room.id);
        let events = feed.map_or(&[][..], |feed| feed.events.as_slice());
        let live = replying(events);
        let busy = self.agents.panel.busy;
        let available = self.out.is_some() && !busy;
        let id = room.id.clone();
        let (stop_id, rename_id, disband_id, save_id, send_id) =
            (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let confirm = self.agents.panel.confirm_disband;
        let replying_names: Vec<String> = live
            .iter()
            .map(|member| room.member_label(member).unwrap_or_else(|| member.clone()))
            .collect();
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(match &self.agents.panel.rename {
                        Some(field) => div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(super::text_field(field)))
                            .child(
                                action_button("room-rename-save", tr("保存"), available).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if available {
                                            this.submit_room_rename(&save_id, cx)
                                        }
                                    }),
                                ),
                            )
                            .child(
                                action_button("room-rename-cancel", tr("取消"), true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.agents.panel.rename = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(ink(INK))
                            .child(room.name.clone()),
                    })
                    .children((!live.is_empty()).then(|| {
                        icon_button("room-stop", icons::STOP, tr("停止回复")).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if this.out.is_some() {
                                    this.stop_room(&stop_id, cx)
                                }
                            },
                        ))
                    }))
                    .child(
                        icon_button("room-rename", icons::RENAME, tr("改名")).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.start_room_rename(&rename_id, window, cx)
                            }),
                        ),
                    )
                    .child(
                        icon_button("room-disband", icons::ARCHIVE, tr("解散群聊")).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if this.out.is_some() {
                                    this.disband_room(&disband_id, cx)
                                }
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(room.members.iter().map(|member| {
                        let label = if member.display_name.is_empty() {
                            member.handle.clone()
                        } else {
                            member.display_name.clone()
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .pl(px(2.))
                            .pr_2()
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgb(0xf1f4f9))
                            .text_size(px(11.))
                            .text_color(ink(SECONDARY))
                            .child(self.member_avatar(&member.profile, 16.))
                            .child(label)
                            .child(
                                div()
                                    .text_color(ink(MUTED))
                                    .child(format!("@{}", member.handle)),
                            )
                    })),
            )
            .children(confirm.then(|| {
                let yes = id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(5.))
                    .bg(rgb(0xfff3f2))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(ink(DANGER))
                            .child(tr("解散后这个群聊就不能再发消息了，确定吗？")),
                    )
                    .child(action_button("room-disband-no", tr("取消"), true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.agents.panel.confirm_disband = false;
                            cx.notify();
                        }),
                    ))
                    .child(
                        action_button("room-disband-yes", tr("解散"), available)
                            .text_color(ink(DANGER))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.out.is_some() {
                                    this.disband_room(&yes, cx)
                                }
                            })),
                    )
            }));
        let mut log = div()
            .id("room-log")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_2();
        if let Some(feed) = feed {
            log = log.track_scroll(&feed.scroll);
        }
        log = log
            .children(
                (events.iter().all(|event| event.line.is_none())
                    && feed.is_none_or(|feed| !feed.loading))
                .then(|| {
                    quiet(tr(
                        "还没有消息。发一句话，用 @ 点名某个成员，或者 @all 叫所有人。",
                    ))
                    .mt_4()
                    .text_center()
                }),
            )
            .children(events.iter().filter_map(|event| {
                let line = event.line.as_ref()?;
                Some(match line {
                    Line::User(text) => div().flex().justify_end().pl(px(60.)).child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(10.))
                            .bg(rgb(USER_MESSAGE_BACKGROUND))
                            .border_1()
                            .border_color(rgb(USER_MESSAGE_BORDER))
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(ink(INK))
                            .child(text.clone()),
                    ),
                    Line::Member { member, text } => div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .pr(px(40.))
                        .child(self.member_avatar(&event.member, 26.).mt(px(2.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(ink(MUTED))
                                        .child(member.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(20.))
                                        .text_color(ink(INK))
                                        .child(text.clone()),
                                ),
                        ),
                    Line::Status(text) => div()
                        .flex()
                        .justify_center()
                        .child(quiet(text.clone()).text_size(px(10.5))),
                })
            }));
        let composer = self.agents.panel.composer.clone();
        let sending = feed.is_some_and(|feed| feed.sending > 0);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(log)
            .children((!replying_names.is_empty()).then(|| {
                quiet(crate::i18n::format_text!(
                    "{} 正在回复…",
                    "{} replying…",
                    replying_names.join("、")
                ))
                .px_3()
                .pb_1()
                .text_color(ink(ACCENT))
            }))
            .children((!self.agents.groups_driver).then(|| {
                error_note(tr("网关的群聊服务没有运行，成员暂时不会回复"))
                    .mx_3()
                    .mb_1()
            }))
            .children(
                feed.and_then(|feed| feed.error.clone())
                    .or_else(|| self.agents.panel.error.clone())
                    .map(|error| error_note(error).mx_3().mb_1()),
            )
            .children(composer.map(|composer| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        div()
                            .flex_1()
                            .child(super::text_field(&composer).disabled(self.out.is_none())),
                    )
                    .child(
                        primary(
                            "room-send",
                            if sending {
                                tr("发送中")
                            } else {
                                tr("发送")
                            },
                            self.out.is_some(),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.agents.panel.selection == Selection::Room(send_id.clone()) {
                                    this.send_room_message(window, cx)
                                }
                            },
                        )),
                    )
            }))
    }
}

fn quiet(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(ink(MUTED))
        .child(text.into())
}

fn error_note(text: impl Into<SharedString>) -> Div {
    quiet(text)
        .text_color(ink(DANGER))
        .bg(rgb(0xfff3f2))
        .rounded(px(4.))
        .px_2()
        .py_1()
}

fn list_heading(text: &'static str) -> Div {
    div()
        .px_2()
        .pt_2()
        .pb_1()
        .text_size(px(10.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(ink(MUTED))
        .child(text)
}

fn section(label: &'static str, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .pt_2()
        .border_t_1()
        .border_color(rgb(LINE))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(ink(MUTED))
                .child(label),
        )
        .child(body)
}

fn field(label: &'static str, input: impl IntoElement) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .child(quiet(label))
        .child(input)
}

fn empty_state(icon: &'static str, text: &'static str) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .px_3()
        .child(svg_symbol(icon, 24., MUTED))
        .child(quiet(text))
}

fn action_button(id: &'static str, label: &'static str, enabled: bool) -> Stateful<Div> {
    control(id, label)
        .bg(rgb(SURFACE))
        .border_1()
        .border_color(rgb(LINE))
        .when(!enabled, |button| button.opacity(0.55).cursor_default())
}

fn check_box(on: bool) -> Div {
    div()
        .size(px(14.))
        .flex_none()
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { 0xb7bfcc }))
        .when(on, |box_| box_.bg(rgb(ACCENT)))
        .flex()
        .items_center()
        .justify_center()
        .children(on.then(|| div().size(px(6.)).rounded(px(1.)).bg(gpui::rgb(0xffffff))))
}

fn swatch(
    id: impl Into<gpui::ElementId>,
    color: Option<u32>,
    selected: bool,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .border_2()
        .border_color(if selected {
            rgb(INK)
        } else {
            gpui::rgb(0xffffff).alpha(0.)
        })
        .p(px(2.))
        .child(match color {
            Some(color) => div().size_full().rounded_full().bg(gpui::rgb(color)),
            None => div()
                .size_full()
                .rounded_full()
                .border_1()
                .border_color(rgb(0xb7bfcc))
                .flex()
                .items_center()
                .justify_center()
                .child(svg_symbol(icons::NO_COLOR, 10., MUTED)),
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(form) = this.agents.panel.agent_form.as_mut() {
                form.color = color;
                cx.notify();
            }
        }))
}
