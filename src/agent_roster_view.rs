//! Agents tab search filters, row menus and section controls.
use super::super::{tab_view::menu_item, text_field};
use super::*;
use crate::settings::BotSection;
use gpui::{Anchor, WeakEntity};
use gpui_component::{
    WindowExt,
    input::InputState,
    menu::{ContextMenuExt, PopupMenu},
};

#[derive(Clone)]
struct AgentDrag {
    gateway: String,
    name: String,
    title: String,
    face: Face,
}

impl gpui::Render for AgentDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        panel()
            .w(px(168.))
            .h(px(28.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .shadow_md()
            .text_size(px(12.))
            .text_color(ink(SECONDARY))
            .child(avatar(&self.face, 18.))
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

impl Desktop {
    pub(super) fn roster_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let desktop = cx.weak_entity();
        let groups = self.agents.groups_capable == Some(true);
        let kind = self.agents.organization.kind;
        let activity = self.agents.organization.activity;
        let filtered = kind != Kind::All || activity != ActivityFilter::All;
        Button::new("roster-filters")
            .ghost()
            .compact()
            .size(px(21.))
            .p_0()
            .tooltip(tr("筛选智能体和群聊"))
            .when(filtered, |button| button.bg(rgb(SELECTED)))
            .child(svg_symbol(
                icons::LIST_DETAILS,
                14.,
                if filtered { ACCENT } else { MUTED },
            ))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                if groups {
                    menu = menu.label(tr("类型"));
                    for (value, label) in [
                        (Kind::All, tr("全部类型")),
                        (Kind::Agents, tr("智能体")),
                        (Kind::Rooms, tr("群聊")),
                    ] {
                        let target = desktop.clone();
                        menu =
                            menu.item(PopupMenuItem::new(label).checked(value == kind).on_click(
                                move |_, _, cx| {
                                    let _ = target.update(cx, |this, cx| {
                                        this.agents.organization.kind = value;
                                        cx.notify();
                                    });
                                },
                            ));
                    }
                    menu = menu.separator();
                }
                menu = menu.label(tr("活跃度"));
                for (value, label) in [
                    (ActivityFilter::All, tr("不限时间")),
                    (ActivityFilter::Active, tr("当前活跃")),
                    (ActivityFilter::Recent, tr("近 7 天活跃")),
                    (ActivityFilter::Older, tr("近 7 天未活跃")),
                ] {
                    let target = desktop.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(activity == value)
                            .on_click(move |_, _, cx| {
                                let _ = target.update(cx, |this, cx| {
                                    this.agents.organization.activity = value;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu.separator().item(menu_item(
                    &desktop,
                    tr("清除筛选"),
                    icons::CLEAR_ALL,
                    filtered,
                    |this, _, cx| {
                        this.agents.organization.kind = Kind::All;
                        this.agents.organization.activity = ActivityFilter::All;
                        cx.notify();
                    },
                ))
            })
    }

    pub(super) fn agent_row_menu(
        &self,
        row: Stateful<Div>,
        agent: &Agent,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if !self.can_organize() {
            return row.into_any_element();
        }
        let desktop = cx.weak_entity();
        let name = agent.name.clone();
        let build = move |menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
            agent_menu(menu, &name, &desktop, cx)
        };
        row.when(
            !self.settings.bot_sections.is_empty() && !agent.hidden,
            |row| {
                row.on_drag(
                    AgentDrag {
                        gateway: self.settings.workspace_key().to_owned(),
                        name: agent.name.clone(),
                        title: agent.title.clone(),
                        face: self.agent_face(agent),
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
            },
        )
        .child(
            div()
                .id("agent-row-actions")
                .flex()
                .flex_none()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Button::new("agent-menu")
                        .ghost()
                        .compact()
                        .size(px(21.))
                        .p_0()
                        .tooltip(tr("智能体操作"))
                        .child(
                            svg_symbol(icons::KEBAB, 14., MUTED)
                                .invisible()
                                .group_hover("sidebar-agent", |style| style.visible()),
                        )
                        .dropdown_menu_with_anchor(Anchor::TopRight, build.clone()),
                ),
        )
        .context_menu(build)
        .into_any_element()
    }

    pub(super) fn section_heading(
        &self,
        section: &BotSection,
        count: usize,
        open: bool,
        filtered: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let desktop = cx.weak_entity();
        let id = section.id.clone();
        let toggle = id.clone();
        let destination = id.clone();
        let index = self
            .settings
            .bot_sections
            .iter()
            .position(|s| s.id == id)
            .unwrap_or_default();
        let last = index + 1 == self.settings.bot_sections.len();
        div()
            .id(SharedString::from(format!("roster-section-{id}")))
            .mt_1()
            .h(px(26.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .rounded(px(5.))
            .text_size(px(11.))
            .text_color(ink(MUTED))
            .when(!filtered, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(rgb(super::super::sidebar_view::SIDEBAR_HOVER)))
                    .child(svg_symbol(
                        if open {
                            icons::CHEVRON_DOWN
                        } else {
                            icons::CHEVRON_RIGHT
                        },
                        11.,
                        MUTED,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let collapsed = &mut this.agents.organization.collapsed;
                        if !collapsed.remove(&toggle) {
                            collapsed.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
            })
            .when(self.can_organize(), |heading| {
                heading
                    .drag_over::<AgentDrag>(|style, _, _, _| style.bg(rgb(SELECTED)))
                    .on_drop(cx.listener(move |this, drag: &AgentDrag, _, cx| {
                        if drag.gateway == this.settings.workspace_key() {
                            this.file_agent(&drag.name, Some(&destination), cx);
                        }
                    }))
            })
            .child(div().min_w_0().truncate().child(section.name.clone()))
            .child(div().text_color(ink(0xa3abb8)).child(count.to_string()))
            .child(div().flex_1())
            .children(self.can_organize().then(|| {
                div()
                    .id("section-actions")
                    .flex()
                    .flex_none()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("section-menu")
                            .ghost()
                            .compact()
                            .size(px(21.))
                            .p_0()
                            .tooltip(tr("管理分组"))
                            .child(svg_symbol(icons::ELLIPSIS, 13., MUTED))
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                                let rename = id.clone();
                                menu = menu.item(menu_item(
                                    &desktop,
                                    tr("重命名…"),
                                    icons::RENAME,
                                    true,
                                    move |this, window, cx| {
                                        this.section_dialog(
                                            SectionEdit::Rename(rename.clone()),
                                            window,
                                            cx,
                                        )
                                    },
                                ));
                                for (delta, label, icon, enabled) in [
                                    (-1, tr("上移"), icons::ARROW_UP, index > 0),
                                    (1, tr("下移"), icons::ARROW_DOWN, !last),
                                ] {
                                    let id = id.clone();
                                    menu = menu.item(menu_item(
                                        &desktop,
                                        label,
                                        icon,
                                        enabled,
                                        move |this, _, cx| this.move_section(&id, delta, cx),
                                    ));
                                }
                                let delete = id.clone();
                                menu.separator().item(menu_item(
                                    &desktop,
                                    tr("删除分组"),
                                    icons::TAB_CLOSE,
                                    true,
                                    move |this, window, cx| {
                                        this.section_dialog(
                                            SectionEdit::Delete(delete.clone()),
                                            window,
                                            cx,
                                        )
                                    },
                                ))
                            }),
                    )
            }))
    }

    pub(super) fn section_dialog(
        &self,
        edit: SectionEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, current) = match &edit {
            SectionEdit::Create(_) => (tr("新建分组"), String::new()),
            SectionEdit::Rename(id) | SectionEdit::Delete(id) => {
                let Some(section) = self.settings.bot_sections.iter().find(|s| s.id == *id) else {
                    return;
                };
                (
                    if matches!(edit, SectionEdit::Rename(_)) {
                        tr("重命名分组")
                    } else {
                        tr("删除分组")
                    },
                    section.name.clone(),
                )
            }
        };
        let delete = matches!(edit, SectionEdit::Delete(_));
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("分组名称"))
                .default_value(current.clone())
        });
        let desktop = cx.weak_entity();
        let field = input.clone();
        let save = move |cx: &mut gpui::App| {
            let name = field.read(cx).value();
            desktop
                .update(cx, |this, cx| this.edit_section(&edit, &name, cx))
                .unwrap_or(false)
        };
        let focus = input.focus_handle(cx);
        window.open_dialog(cx, move |dialog, window, _| {
            let submit = save.clone();
            let confirm = save.clone();
            dialog
                .title(title)
                .w((window.viewport_size().width - px(32.)).min(px(400.)))
                .bg(rgb(SURFACE))
                .text_color(ink(INK))
                .when(delete, |dialog| {
                    dialog
                        .child(div().truncate().child(current.clone()))
                        .child(quiet(tr("只删除分组，保留其中的智能体。")))
                })
                .when(!delete, |dialog| dialog.child(text_field(&input)))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            control("section-cancel", tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            primary(
                                "section-save",
                                if delete {
                                    tr("删除分组")
                                } else {
                                    tr("保存")
                                },
                                true,
                            )
                            .on_click(move |_, window, cx| {
                                if submit(cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                        ),
                )
                .on_ok(move |_, _, cx| confirm(cx))
        });
        if !delete {
            focus.focus(window, cx);
        }
    }
}

fn agent_menu(
    mut menu: PopupMenu,
    name: &str,
    desktop: &WeakEntity<Desktop>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = desktop.upgrade() else {
        return menu;
    };
    let state = entity.read(cx);
    let Some(agent) = state.agents.agent(name) else {
        return menu;
    };
    if state.can_duplicate_agent(agent) {
        let source = name.to_owned();
        menu = menu.item(menu_item(
            desktop,
            tr("复制智能体"),
            icons::COPY,
            true,
            move |this, window, cx| this.duplicate_agent(&source, window, cx),
        ));
    }
    let pin = name.to_owned();
    menu = menu
        .min_w(px(160.))
        .max_h(px(360.))
        .scrollable(true)
        .item(menu_item(
            desktop,
            if agent.pinned() {
                tr("取消置顶")
            } else {
                tr("置顶")
            },
            icons::PIN,
            true,
            move |this, _, cx| this.toggle_agent_pin(&pin, cx),
        ));
    if state.agents.screens.supports_auto_open(name) {
        let profile = name.to_owned();
        let target = desktop.clone();
        menu = menu.item(
            PopupMenuItem::new(tr("自动打开屏幕"))
                .checked(agent.screen_auto_open())
                .on_click(move |_, _, cx| {
                    let _ =
                        target.update(cx, |this, cx| this.toggle_screen_auto_open(&profile, cx));
                }),
        );
    }
    menu = menu.separator().label(tr("移到分组"));
    let sections = &state.settings.bot_sections;
    let current = agent.section_id();
    for section in sections.iter().map(Some).chain(std::iter::once(None)) {
        let id = section.map(|s| s.id.clone());
        let name = name.to_owned();
        let target = desktop.clone();
        let label = section.map_or_else(|| tr("未分组").to_owned(), |s| s.name.clone());
        menu = menu.item(
            PopupMenuItem::new(label)
                .checked(id.as_deref() == current)
                .on_click(move |_, _, cx| {
                    let _ = target.update(cx, |this, cx| this.file_agent(&name, id.as_deref(), cx));
                }),
        );
    }
    let name = name.to_owned();
    menu.item(menu_item(
        desktop,
        tr("新建分组"),
        icons::PLUS,
        true,
        move |this, window, cx| {
            this.section_dialog(SectionEdit::Create(Some(name.clone())), window, cx)
        },
    ))
}
