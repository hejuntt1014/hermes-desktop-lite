use gpui::{
    Anchor, AnyElement, Context, Div, SharedString, WeakEntity, Window, div, prelude::*, px,
};
use gpui_component::{
    Icon,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
};
use serde_json::json;

use super::{
    ACCENT, DANGER, Desktop, MUTED, SECONDARY, SELECTED, caption, control, icon_button, primary,
    sidebar_tree, svg_symbol,
    tab_view::{menu_handler, session_menu_item},
    text_field,
};
use crate::{
    app::projects::{self, Dialog, Project},
    i18n::text as tr,
    icons,
    session::SessionTarget,
    theme::{ink, rgb},
};

#[derive(PartialEq)]
pub(super) enum ProjectItem {
    Header,
    Archived,
    Project(String),
    Session(String),
    Footer,
}

impl Desktop {
    pub(super) fn project_items(&self) -> Vec<ProjectItem> {
        let state = &self.projects;
        let mut items = vec![ProjectItem::Header];
        if state.collapsed {
            return items;
        }
        for p in state.items.iter().filter(|p| !p.archived) {
            items.push(ProjectItem::Project(p.id.clone()));
            if state.expanded.as_ref() == Some(&p.id) {
                items.extend(
                    state
                        .page
                        .rows
                        .iter()
                        .map(|s| ProjectItem::Session(s.id.clone())),
                );
                if state.page.rows.is_empty() || state.page.cursor.is_some() {
                    items.push(ProjectItem::Footer);
                }
            }
        }
        if state.items.iter().any(|p| p.archived) {
            items.push(ProjectItem::Archived);
            if state.show_archived {
                items.extend(
                    state
                        .items
                        .iter()
                        .filter(|p| p.archived)
                        .map(|p| ProjectItem::Project(p.id.clone())),
                );
            }
        }
        items
    }

    pub(super) fn project_row(
        &self,
        item: &ProjectItem,
        now: i64,
        desktop: WeakEntity<Self>,
        reduce_motion: bool,
    ) -> AnyElement {
        let state = &self.projects;
        let row = div()
            .h(px(26.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(12.))
            .text_color(ink(SECONDARY));
        match item {
            ProjectItem::Header | ProjectItem::Archived => {
                let archived = matches!(item, ProjectItem::Archived);
                let open = if archived {
                    state.show_archived
                } else {
                    !state.collapsed
                };
                let color = if archived { MUTED } else { ACCENT };
                let toggle = desktop.clone();
                let refresh = desktop.clone();
                row.text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(ink(color))
                    .child(
                        div()
                            .id(if archived {
                                "toggle-archived-projects"
                            } else {
                                "toggle-projects"
                            })
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .cursor_pointer()
                            .child(svg_symbol(
                                if open {
                                    icons::CHEVRON_DOWN
                                } else {
                                    icons::CHEVRON_RIGHT
                                },
                                11.,
                                color,
                            ))
                            .child(if archived {
                                tr("已归档项目")
                            } else {
                                tr("项目")
                            })
                            .on_click(move |_, _, cx| {
                                let _ = toggle.update(cx, |this, cx| {
                                    if archived {
                                        this.projects.show_archived = !open;
                                    } else {
                                        this.projects.collapsed = open;
                                    }
                                    this.sidebar_list.invalidate();
                                    cx.notify();
                                });
                            }),
                    )
                    .when(!archived, |row| {
                        row.child(
                            icon_button("refresh-projects", icons::REFRESH, tr("刷新项目"))
                                .on_click(move |_, _, cx| {
                                    let _ = refresh.update(cx, |this, cx| {
                                        if !this.projects.busy() {
                                            this.project_call(projects::LIST, json!({}));
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                    .when(!archived && state.available(projects::CREATE), |row| {
                        row.child(
                            icon_button("new-project", icons::ADD, tr("新建项目")).on_click(
                                move |_, window, cx| {
                                    let _ = desktop.update(cx, |this, cx| {
                                        this.open_project_dialog(projects::CREATE, "", window, cx)
                                    });
                                },
                            ),
                        )
                    })
                    .into_any_element()
            }
            ProjectItem::Project(id) => {
                let Some(project) = state.get(id) else {
                    return div().into_any_element();
                };
                let open = state.expanded.as_ref() == Some(id);
                let active = state.active == *id;
                let color = if active { ACCENT } else { MUTED };
                let browse = !project.archived && state.can_browse();
                let can_create = !project.archived
                    && (project.primary_path.is_some()
                        || state.can_move()
                        || (self.canonical && state.membership != Some(false)));
                let toggle = desktop.clone();
                let trigger = desktop.clone();
                let new_chat = desktop.clone();
                let open_id = id.clone();
                let chat_id = id.clone();
                let menu_id = id.clone();
                let context_id = id.clone();
                row.id(SharedString::from(format!("project-{id}")))
                    .rounded(px(3.))
                    .hover(|s| s.bg(rgb(SELECTED)))
                    .child(
                        div()
                            .id("project-name")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(svg_symbol(
                                if project.archived {
                                    icons::ARCHIVE
                                } else if open {
                                    icons::FOLDER_OPENED
                                } else {
                                    icons::FOLDER
                                },
                                14.,
                                color,
                            ))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(active, |s| s.text_color(ink(ACCENT)))
                                    .child(project.name.clone()),
                            )
                            .when_some(state.counts.get(id), |row, count| {
                                row.child(caption_owned(count.to_string()))
                            })
                            .when(browse, |row| {
                                row.cursor_pointer().on_click(move |_, _, cx| {
                                    let _ = toggle
                                        .update(cx, |this, cx| this.toggle_project(&open_id, cx));
                                })
                            }),
                    )
                    .when(can_create, |row| {
                        row.child(
                            icon_button("project-chat", icons::ADD, tr("在项目中新建会话"))
                                .on_click(move |_, window, cx| {
                                    let _ = new_chat.update(cx, |this, cx| {
                                        this.new_project_chat(&chat_id, window, cx)
                                    });
                                }),
                        )
                    })
                    .child(
                        Button::new("project-actions")
                            .ghost()
                            .compact()
                            .size(px(21.))
                            .p_0()
                            .tooltip(tr("项目操作"))
                            .child(svg_symbol(icons::KEBAB, 14., MUTED))
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                                project_menu(menu, &trigger, &menu_id, cx)
                            }),
                    )
                    .context_menu(move |menu, _, cx| project_menu(menu, &desktop, &context_id, cx))
                    .into_any_element()
            }
            ProjectItem::Session(id) => {
                let Some(session) = state.page.rows.iter().find(|r| &r.id == id) else {
                    return div().into_any_element();
                };
                let session = self
                    .profile_summary(&session.profile, id)
                    .unwrap_or(session);
                div()
                    .id(SharedString::from(format!("project-session-{id}")))
                    .pl(px(14.))
                    .child(self.session_row(
                        sidebar_tree::Entry {
                            row: session,
                            depth: 0,
                            last: true,
                        },
                        now,
                        desktop,
                        reduce_motion,
                    ))
                    .into_any_element()
            }
            ProjectItem::Footer => {
                if state.loading() {
                    row.pl(px(28.))
                        .child(caption(tr("正在读取会话…")))
                        .into_any_element()
                } else if state.page.cursor.is_some() {
                    control("more-project-sessions", tr("加载更多"))
                        .on_click(move |_, _, cx| {
                            let _ = desktop.update(cx, |this, cx| {
                                if !this.projects.loading() {
                                    this.load_project_sessions(true);
                                }
                                cx.notify();
                            });
                        })
                        .into_any_element()
                } else {
                    row.pl(px(28.))
                        .child(caption(tr("暂无会话")))
                        .into_any_element()
                }
            }
        }
    }

    pub(in crate::app) fn project_dialog_body(
        &self,
        dialog: &Dialog,
        cx: &mut Context<Self>,
    ) -> (&'static str, Div) {
        let state = &self.projects;
        let busy = state.busy();
        let name = dialog.field.read(cx).value();
        let path = dialog.folder.read(cx).value();
        let mut body = div().flex().flex_col().gap_3();
        let (title, submit, enabled) = match dialog.method {
            projects::GET => {
                if let Some(project) = state.get(&dialog.id) {
                    body = body.child(self.folder_rows(project, cx));
                }
                if state.available(projects::ADD) {
                    body = body.child(text_field(&dialog.folder).disabled(busy));
                }
                (tr("项目文件夹"), tr("添加文件夹"), !path.trim().is_empty())
            }
            projects::DELETE => {
                body = body
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(ink(DANGER))
                            .child(name),
                    )
                    .child(caption(tr("删除项目不会删除会话或文件夹。")));
                (tr("删除项目？"), tr("删除"), true)
            }
            method => {
                body = body.child(text_field(&dialog.field).disabled(busy));
                if method == projects::CREATE {
                    body = body
                        .child(caption(tr("主文件夹（可选）")))
                        .child(text_field(&dialog.folder).disabled(busy));
                }
                (
                    if method == projects::CREATE {
                        tr("新建项目")
                    } else {
                        tr("重命名项目")
                    },
                    tr("保存"),
                    !name.trim().is_empty(),
                )
            }
        };
        body = body
            .children(
                dialog
                    .error
                    .clone()
                    .map(|s| caption_owned(s).text_color(ink(DANGER))),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .child(
                        control(
                            "cancel-project",
                            if dialog.method == projects::GET {
                                tr("关闭")
                            } else {
                                tr("取消")
                            },
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| {
                                this.close_project_dialog(window, cx)
                            }),
                        ),
                    )
                    .when(
                        dialog.method != projects::GET || state.available(projects::ADD),
                        |row| {
                            row.child(primary("save-project", submit, enabled && !busy).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.submit_project_dialog(window, cx)
                                }),
                            ))
                        },
                    ),
            );
        (title, body)
    }

    fn folder_rows(&self, project: &Project, cx: &mut Context<Self>) -> Div {
        let state = &self.projects;
        let mut folders = div()
            .id("project-folders")
            .max_h(px(210.))
            .overflow_y_scroll();
        for (index, folder) in project.folders.iter().enumerate() {
            let mut row = div()
                .id(("folder", index))
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_color(ink(SECONDARY))
                        .child(folder.path.clone()),
                );
            if folder.is_primary {
                row = row.child(caption(tr("主文件夹")));
            }
            for (method, label) in [
                (projects::PRIMARY, tr("设为主文件夹")),
                (projects::REMOVE, tr("移除")),
            ] {
                if !state.available(method) || (method == projects::PRIMARY && folder.is_primary) {
                    continue;
                }
                let params = json!({"id":project.id,"path":folder.path});
                row = row.child(control(method, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !this.projects.busy() {
                            this.project_call(method, params.clone());
                            cx.notify();
                        }
                    },
                )));
            }
            folders = folders.child(row);
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(caption_owned(project.name.clone()))
            .child(folders)
    }
}

fn caption_owned(text: String) -> Div {
    div().text_size(px(11.)).text_color(ink(MUTED)).child(text)
}

fn project_menu(
    mut menu: PopupMenu,
    desktop: &WeakEntity<Desktop>,
    id: &str,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = desktop.upgrade() else {
        return menu;
    };
    let app = entity.read(cx);
    let state = &app.projects;
    let Some(project) = state.get(id) else {
        return menu;
    };
    let active = state.active == id;
    let archived = project.archived;
    let enabled = !state.busy();
    for (method, label, glyph) in [
        (projects::UPDATE, tr("重命名…"), icons::RENAME),
        (projects::GET, tr("项目文件夹"), icons::FOLDER_OPENED),
        (
            projects::ACTIVE,
            if active {
                tr("取消当前项目")
            } else {
                tr("设为当前项目")
            },
            icons::MODEL_STAR,
        ),
        (
            projects::ARCHIVE,
            if archived {
                tr("取消归档")
            } else {
                tr("归档")
            },
            icons::ARCHIVE,
        ),
        (projects::DELETE, tr("删除项目…"), icons::TAB_CLOSE),
    ] {
        if (archived && method == projects::ACTIVE)
            || (method != projects::GET && !state.available(method))
        {
            continue;
        }
        let id = id.to_owned();
        let profile = state.profile.clone();
        let workspace = app.settings.workspace_key().to_owned();
        menu = menu.item(session_menu_item(
            desktop,
            label,
            glyph,
            enabled,
            move |this, window, cx| {
                if this.settings.workspace_key() != workspace
                    || this.projects.profile != profile
                    || this.projects.busy()
                    || this.projects.get(&id).is_none()
                {
                    return;
                }
                match method {
                    projects::ARCHIVE => {
                        this.project_call(method, json!({"id":id,"restore":archived}))
                    }
                    projects::ACTIVE => {
                        this.project_call(method, json!({"id":(!active).then_some(&id)}))
                    }
                    _ => this.open_project_dialog(method, &id, window, cx),
                }
                cx.notify();
            },
        ));
    }
    menu
}

pub(super) fn move_menu(
    menu: PopupMenu,
    desktop: &WeakEntity<Desktop>,
    target: &SessionTarget,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = desktop.upgrade() else {
        return menu;
    };
    let app = entity.read(cx);
    let state = &app.projects;
    if state.profile != target.profile || !state.can_move() {
        return menu;
    }
    let choices: Vec<_> = state
        .items
        .iter()
        .filter(|p| !p.archived)
        .map(|p| (Some(p.id.clone()), p.name.clone()))
        .collect();
    if choices.is_empty() && state.items.is_empty() {
        return menu;
    }
    let desktop = desktop.clone();
    let target = target.clone();
    let workspace = app.settings.workspace_key().to_owned();
    menu.submenu_with_icon(
        Some(Icon::default().path(icons::FOLDER)),
        tr("移至项目"),
        window,
        cx,
        move |mut menu, _, _| {
            for (id, label) in choices
                .iter()
                .cloned()
                .chain([(None, tr("移出项目").to_owned())])
            {
                if id.is_none() && !choices.is_empty() {
                    menu = menu.separator();
                }
                let target = target.clone();
                let workspace = workspace.clone();
                menu = menu.item(menu_handler(
                    PopupMenuItem::new(label),
                    &desktop,
                    true,
                    move |this, window, cx| {
                        if this.settings.workspace_key() == workspace
                            && this.projects.profile == target.profile
                            && this.projects.can_move()
                        {
                            this.patch_session(
                                &target.id,
                                &target.profile,
                                projects::membership_patch(id.as_deref()),
                                window,
                                cx,
                            );
                        }
                    },
                ));
            }
            menu
        },
    )
}
