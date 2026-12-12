use chrono::{DateTime, Local};
use gpui::{Context, Div, SharedString, Stateful, div, prelude::*, px};
use gpui_component::{WindowExt, button::ButtonVariant};

use crate::{
    app::session_control::{Action, Goal, Kind, Schedule, Status, Target},
    i18n::{format_text, text as tr},
    icons,
    session::{Session, compact_preview, string},
    style::{ACCENT, MUTED, SECONDARY},
    theme::{ink, rgb},
};

use super::{Desktop, LINE, control, icon_button, primary, svg_symbol, text_field};

impl Desktop {
    pub(super) fn composer_controls(
        &self,
        key: &str,
        session: &Session,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = &session.controls;
        let snapshot = &state.snapshot;
        let target = Target::new(key, session);
        let writable = !self.work_monitor.controls_read_only;
        let busy = self.control_pending(key, false) || session.loading;
        let mut card = div()
            .w_full()
            .flex_none()
            .rounded(px(5.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(0xf8f9fb))
            .text_size(px(11.5))
            .text_color(ink(MUTED));

        for kind in Kind::ALL {
            let Some(status) = snapshot.status(kind) else {
                continue;
            };
            let open = state.expanded == Some(kind);
            let (label, icon, clear, title, summary) = match kind {
                Kind::Goal => {
                    let goal = snapshot.goal.as_ref().unwrap();
                    (
                        tr("目标"),
                        icons::LIST_DETAILS,
                        tr("清除目标"),
                        &goal.title,
                        goal_summary(goal),
                    )
                }
                Kind::Loop => {
                    let schedule = snapshot.recurring.as_ref().unwrap();
                    (
                        tr("循环"),
                        icons::REFRESH,
                        tr("停止循环"),
                        &schedule.prompt,
                        schedule_summary(schedule),
                    )
                }
                Kind::Heartbeat => {
                    let schedule = snapshot.heartbeat.as_ref().unwrap();
                    (
                        tr("心跳"),
                        icons::ACTIVITY,
                        tr("清除心跳"),
                        &schedule.prompt,
                        schedule_summary(schedule),
                    )
                }
            };
            let owner = target.clone();
            let mut header = div()
                .id(SharedString::from(format!("control-{}", kind.name())))
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(25.))
                .pl(px(9.))
                .pr(px(5.))
                .cursor_pointer()
                .hover(|row| row.bg(rgb(0xeff2f8)))
                .child(svg_symbol(
                    if open {
                        icons::CHEVRON_DOWN
                    } else {
                        icons::CHEVRON_RIGHT
                    },
                    12.,
                    MUTED,
                ))
                .child(svg_symbol(
                    icon,
                    13.,
                    if status == Status::Active {
                        ACCENT
                    } else {
                        MUTED
                    },
                ))
                .child(label)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(format!("{summary} · {}", compact_preview(title, 100))),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.toggle_control(&owner, kind, window, cx)
                }));
            if writable && busy {
                header = header.child(tr("请稍候"));
            } else if writable {
                if kind == Kind::Goal
                    && snapshot
                        .goal
                        .as_ref()
                        .is_some_and(|g| g.wait_barrier.is_some())
                {
                    header =
                        header.child(action_button(&target, tr("解除等待"), Action::Unwait, cx));
                }
                if status != Status::Done {
                    let (label, action) = if status == Status::Paused {
                        (tr("恢复"), Action::Resume(kind))
                    } else {
                        (tr("暂停"), Action::Pause(kind))
                    };
                    header = header.child(action_button(&target, label, action, cx));
                }
                // /loop stop falls through to the heartbeat when no live loop remains.
                if !(kind == Kind::Loop && status == Status::Done && snapshot.heartbeat.is_some()) {
                    header = header.child(remove_button(
                        &target,
                        clear,
                        title,
                        Action::Clear(kind),
                        cx,
                    ));
                }
            }
            card = card.child(header);
            if open {
                let mut details = div()
                    .id(SharedString::from(format!("control-{}-{key}", kind.name())))
                    .max_h(px(175.))
                    .overflow_y_scroll()
                    .pl(px(27.))
                    .pr(px(10.))
                    .pb(px(6.))
                    .line_height(px(16.))
                    .child(div().text_color(ink(SECONDARY)).child(title.clone()));
                match kind {
                    Kind::Goal => {
                        let goal = snapshot.goal.as_ref().unwrap();
                        details = goal_details(details, goal);
                        let edit = writable && status != Status::Done;
                        let mut heading = div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .mt(px(4.))
                            .child(format!("{} · {}", tr("成功标准"), goal.subgoals.len()));
                        if edit && !busy && !goal.subgoals.is_empty() {
                            heading = heading.child(remove_button(
                                &target,
                                tr("清空成功标准"),
                                title,
                                Action::ClearCriteria,
                                cx,
                            ));
                        }
                        details = details.child(heading);
                        for (index, text) in goal.subgoals.iter().enumerate() {
                            let mut row = div()
                                .id(("goal-criterion", index))
                                .flex()
                                .items_start()
                                .gap(px(6.))
                                .min_h(px(23.))
                                .child(div().pt(px(3.)).child(format!("{}.", index + 1)))
                                .child(
                                    div()
                                        .pt(px(3.))
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(ink(SECONDARY))
                                        .child(text.clone()),
                                );
                            if edit && !busy {
                                row = row.child(remove_button(
                                    &target,
                                    tr("移除成功标准"),
                                    text,
                                    Action::Remove(index),
                                    cx,
                                ));
                            }
                            details = details.child(row);
                        }
                        if edit && let Some((input, _)) = &state.editor {
                            let text = input.read(cx).value();
                            let enabled = !busy && !text.trim().is_empty();
                            let owner = target.clone();
                            details = details.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .mt(px(4.))
                                    .gap(px(6.))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            text_field(input)
                                                .h(px(28.))
                                                .text_size(px(12.))
                                                .disabled(busy),
                                        ),
                                    )
                                    .child(primary("add-criterion", tr("添加"), enabled).when(
                                        enabled,
                                        |button| {
                                            button.on_click(cx.listener(move |this, _, _, cx| {
                                                this.change_control(
                                                    &owner,
                                                    Action::Add(text.to_string()),
                                                    cx,
                                                );
                                            }))
                                        },
                                    )),
                            );
                        }
                    }
                    Kind::Loop => {
                        details = schedule_details(details, snapshot.recurring.as_ref().unwrap())
                    }
                    Kind::Heartbeat => {
                        details = schedule_details(details, snapshot.heartbeat.as_ref().unwrap())
                    }
                }
                card = card.child(details);
            }
        }
        card
    }
}

fn action_button(
    target: &Target,
    label: &'static str,
    action: Action,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let owner = target.clone();
    control(label, label)
        .h(px(21.))
        .px(px(5.))
        .text_size(px(11.5))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.change_control(&owner, action.clone(), cx);
        }))
}

fn remove_button(
    target: &Target,
    label: &'static str,
    text: &str,
    action: Action,
    cx: &mut Context<Desktop>,
) -> Stateful<Div> {
    let owner = target.clone();
    let description = compact_preview(text, 160);
    let icon = match action {
        Action::Clear(Kind::Loop) => icons::STOP,
        Action::ClearCriteria => icons::CLEAR_ALL,
        _ => icons::TAB_CLOSE,
    };
    icon_button("remove-control", icon, label).on_click(cx.listener(move |_, _, window, cx| {
        cx.stop_propagation();
        let view = cx.weak_entity();
        let owner = owner.clone();
        let action = action.clone();
        let description = description.clone();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let owner = owner.clone();
            let action = action.clone();
            dialog
                .confirm()
                .title(format_text!("{label}？", "{label}?"))
                .description(description.clone())
                .cancel_text(tr("取消"))
                .ok_text(label)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.change_control(&owner, action.clone(), cx)
                    });
                    true
                })
        });
    }))
}

fn status_text(status: Status) -> &'static str {
    match status {
        Status::Active => tr("运行中"),
        Status::Paused => tr("已暂停"),
        Status::Done => tr("已完成"),
    }
}

fn goal_summary(goal: &Goal) -> String {
    let reason = goal.paused_reason.as_deref().unwrap_or_default();
    let status = if goal.wait_barrier.is_some() {
        tr("等待中")
    } else if goal.status == Status::Paused && reason.starts_with("waiting on you:") {
        tr("等待你处理")
    } else if goal.status == Status::Paused
        && reason.starts_with("judged unachievable")
        && goal.last_verdict.as_deref() == Some("blocked")
    {
        tr("目标受阻")
    } else {
        status_text(goal.status)
    };
    let turns = goal.turns_used;
    let limit = goal.max_turns;
    if limit > 0 {
        format_text!(
            "{status} · {turns}/{limit} 轮",
            "{status} · {turns}/{limit} turns"
        )
    } else {
        format_text!("{status} · {turns} 轮", "{status} · Turns · {turns}")
    }
}

fn local_time(timestamp: f64) -> Option<String> {
    DateTime::from_timestamp(timestamp as i64, 0).map(|t| {
        t.with_timezone(&Local)
            .format(tr("%Y年%-m月%-d日 %H:%M:%S"))
            .to_string()
    })
}

fn goal_details(mut details: Stateful<Div>, goal: &Goal) -> Stateful<Div> {
    if let Some(wait) = &goal.wait_barrier {
        let target = match string(wait, "type") {
            "until" => wait["until_at"]
                .as_f64()
                .and_then(local_time)
                .map(|at| format_text!("等待至 {at}", "Waiting until {at}")),
            "pid" => wait["target"]
                .as_u64()
                .map(|id| format_text!("等待进程 {id}", "Waiting for process {id}")),
            "session" => wait["target"]
                .as_str()
                .map(|id| format_text!("等待会话 {id}", "Waiting for session {id}")),
            _ => None,
        };
        details = details.children(target);
        let reason = string(wait, "reason");
        if !reason.is_empty() {
            details = details.child(reason.to_owned());
        }
    } else {
        let reason = goal
            .paused_reason
            .as_deref()
            .or(goal.last_reason.as_deref());
        if let Some(reason) = reason.filter(|s| *s != "user-paused") {
            let reason = reason
                .strip_prefix("waiting on you: ")
                .or_else(|| reason.strip_prefix("judged unachievable: "))
                .unwrap_or(reason);
            details = details.child(reason.to_owned());
        }
    }
    for (key, label) in [
        ("outcome", tr("预期结果")),
        ("verification", tr("验证方式")),
        ("constraints", tr("限制条件")),
        ("boundaries", tr("范围")),
        ("stop_when", tr("停止条件")),
    ] {
        let text = string(&goal.contract, key);
        if !text.is_empty() {
            details = details.child(format!("{label} · {text}"));
        }
    }
    for gate in &goal.gates {
        details = details.child(format!("{} · {}", tr("验证命令"), string(gate, "command")));
    }
    details
}

fn schedule_summary(schedule: &Schedule) -> String {
    let status = if schedule.deferred_by_goal {
        tr("等待目标完成")
    } else if schedule.awaiting_response && schedule.status == Status::Active {
        tr("等待回复")
    } else {
        status_text(schedule.status)
    };
    let cadence = if schedule.mode.as_deref() == Some("self_paced") {
        tr("自动调整间隔").to_owned()
    } else {
        let seconds = schedule.interval_seconds;
        if seconds % 3600. == 0. {
            format_text!("每 {} 小时", "Every {} h", seconds / 3600.)
        } else if seconds % 60. == 0. {
            format_text!("每 {} 分钟", "Every {} min", seconds / 60.)
        } else {
            format_text!("每 {seconds} 秒", "Every {seconds} s")
        }
    };
    format!("{status} · {cadence}")
}

fn schedule_details(mut details: Stateful<Div>, schedule: &Schedule) -> Stateful<Div> {
    let count = schedule
        .fire_count
        .or(schedule.ticks_fired)
        .unwrap_or_default();
    let limit = schedule
        .times
        .filter(|v| *v > 0)
        .or(schedule.max_ticks)
        .unwrap_or_default();
    details = details.child(if limit > 0 {
        format_text!("已执行 {count}/{limit} 次", "Runs · {count}/{limit}")
    } else {
        format_text!("已执行 {count} 次", "Runs · {count}")
    });
    if schedule.status == Status::Active
        && !schedule.deferred_by_goal
        && !schedule.awaiting_response
    {
        let due = schedule.next_due_at.unwrap_or_else(|| {
            let last = if schedule.last_fired_at > 0. {
                schedule.last_fired_at
            } else {
                schedule.created_at
            };
            last + schedule.interval_seconds
        });
        if due > 0. {
            if due <= Local::now().timestamp() as f64 {
                details = details.child(tr("等待会话空闲"));
            } else if let Some(at) = local_time(due) {
                details = details.child(format!("{} · {at}", tr("下次执行")));
            }
        }
    }
    if let Some(until) = schedule.until.as_deref().filter(|v| !v.is_empty()) {
        details = details.child(format!("{} · {until}", tr("停止条件")));
    }
    details
        .children(
            schedule
                .paused_reason
                .clone()
                .filter(|s| s != "user-paused"),
        )
        .children(schedule.last_stop_reason.clone())
}
