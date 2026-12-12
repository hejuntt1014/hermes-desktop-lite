//! Local PTYs and remote shells share a pane. Hiding it keeps tabs alive. Removing
//! a tab or changing gateways drops its channels and disposes the shell.
mod input;
mod local;
mod screen;
mod shell;
mod socket;

use super::{
    Desktop,
    pane_layout::Pane,
    view::{SELECTED, SURFACE, icon_button, svg_symbol},
    workspace_scope::WorkspaceRequest,
};
use crate::{
    i18n::text as tr,
    icons,
    style::{ACCENT, INK, MUTED},
    theme::{ink, rgb},
};
use gpui::{
    Bounds, Context, Div, Entity, FocusHandle, Pixels, ScrollHandle, Subscription, Task, Window,
    div, prelude::*, px,
};
use gpui_component::tooltip::Tooltip;
use hermes_terminal::{Position, Terminal};
use std::{collections::HashMap, time::Duration};
use tokio::sync::mpsc;

type Size = (usize, usize);

enum Command {
    Input(String),
    Resize(Size),
    Retry(Size),
}

enum Event {
    Ready {
        shell: String,
        cwd: String,
        trimmed: bool,
    },
    Output(Vec<u8>, bool),
    Stopped(Status),
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Connecting,
    StartFailed,
    Live,
    Disconnected,
    Exited,
    Busy,
    Denied,
    Superseded,
}

#[derive(Default)]
pub(super) struct Terminals {
    supported: bool,
    probe: Option<WorkspaceRequest>,
    profiles: HashMap<String, Tabs>,
    pub height: Option<f32>,
}

impl Terminals {
    pub(super) fn resolve_serving_profile(&mut self, name: &str) {
        // A user can open the launch profile's shell while the roster loads.
        if !name.is_empty()
            && let Some(tabs) = self.profiles.remove("")
        {
            self.profiles.entry(name.to_owned()).or_insert(tabs);
        }
    }

    pub(super) fn forget_profile(&mut self, old: &str) {
        // The gateway binds the PTY to the original profile home, including
        // across reattachments. A renamed or recreated profile needs a new PTY.
        self.profiles.remove(old);
    }
}

#[derive(Default)]
struct Tabs {
    items: Vec<Entity<Tab>>,
    active: usize,
    next: usize,
    open: bool,
    scroll: ScrollHandle,
}

struct Tab {
    number: usize,
    title: String,
    status: Status,
    input: mpsc::UnboundedSender<Command>,
    grid: Terminal,
    bounds: Bounds<Pixels>,
    scroll_delta: f32,
    selection: Option<(Position, Position)>,
    anchor: Option<Position>,
    focus: FocusHandle,
    marked: String,
    _keys: Subscription,
    _quit: Option<Subscription>,
    _output: Task<()>,
}

impl Desktop {
    pub(super) fn probe_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone() else {
            return;
        };
        // Native local tickets cannot mint browser socket tickets.
        self.terminals.probe = None;
        self.terminals.supported = gateway.is_local() || gateway.ssh_target().is_some();
        if self.terminals.supported {
            return;
        }
        let fetch = self
            .runtime
            .spawn(async move { socket::ticket(&gateway).await.is_some() });
        let abort = fetch.abort_handle();
        let task = cx.spawn(async move |view, cx| {
            let supported = fetch.await.unwrap_or(false);
            let _ = view.update(cx, |this, cx| {
                this.terminals.supported = supported;
                cx.notify();
            });
        });
        self.terminals.probe = Some(WorkspaceRequest { _task: task, abort });
    }

    fn terminal_profile(&self) -> String {
        self.active_workspace_scope()
            .map(|s| s.profile)
            .unwrap_or_else(|| self.active_profile().to_owned())
    }

    pub(super) fn terminal_available(&self) -> bool {
        self.terminals.supported && self.out.is_some()
    }

    pub(super) fn terminal_open(&self) -> bool {
        self.terminal_available()
            && self
                .terminals
                .profiles
                .get(&self.terminal_profile())
                .is_some_and(|tabs| tabs.open)
    }

    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal_available() {
            return;
        }
        let profile = self.terminal_profile();
        if let Some(tabs) = self.terminals.profiles.get_mut(&profile)
            && !tabs.items.is_empty()
        {
            tabs.open = !tabs.open;
            let focus = tabs.items[tabs.active].read(cx).focus.clone();
            if tabs.open {
                focus.focus(window, cx);
            } else if focus.is_focused(window) {
                self.workspace_focus.focus(window, cx);
            }
            cx.notify();
        } else {
            self.add_terminal(window, cx);
        }
    }

    fn add_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gateway) = self.gateway.clone().filter(|_| self.terminal_available()) else {
            return;
        };
        let profile = self.terminal_profile();
        let cwd = self
            .active_workspace_scope()
            .map(|scope| scope.cwd.to_string())
            .unwrap_or_default();
        let tabs = self.terminals.profiles.entry(profile.clone()).or_default();
        tabs.next += 1;
        let (send, input) = mpsc::unbounded_channel();
        let (events, mut recv) = mpsc::channel(64);
        let local = if gateway.is_local() || gateway.ssh_target().is_some() {
            Some(self.runtime.spawn(local::run(cwd, gateway.ssh_target().cloned(), input, events)))
        } else {
            let host = socket::Host { gateway, profile, cwd };
            self.runtime.spawn(host.run(input, events));
            None
        };
        let desktop = cx.weak_entity();
        let tab = cx.new(|cx: &mut Context<Tab>| {
            let focus = cx.focus_handle();
            let keys = Tab::bind_keys(&focus, cx);
            focus.focus(window, cx);
            let output = cx.spawn(async move |view, cx| {
                while let Some(first) = recv.recv().await {
                    let mut batch = vec![first];
                    while batch.len() < 32
                        && let Ok(event) = recv.try_recv()
                    {
                        batch.push(event);
                    }
                    let mut changed = false;
                    if view
                        .update(cx, |this, cx| {
                            for event in batch {
                                changed |= !matches!(event, Event::Output(..));
                                this.apply(event);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                    if changed {
                        let _ = desktop.update(cx, |_, cx| cx.notify());
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(12))
                        .await;
                }
            });
            Tab {
                number: tabs.next,
                title: String::new(),
                status: Status::Connecting,
                input: send,
                grid: Terminal::new(80, 24),
                bounds: Default::default(),
                scroll_delta: 0.,
                selection: None,
                anchor: None,
                focus,
                marked: String::new(),
                _keys: keys,
                _quit: local.map(|task| {
                    let mut task = Some(task);
                    cx.on_app_quit(move |_, _| {
                        let task = task.take();
                        async move {
                            if let Some(task) = task {
                                task.abort();
                                let _ = task.await;
                            }
                        }
                    })
                }),
                _output: output,
            }
        });
        tabs.active = tabs.items.len();
        tabs.items.push(tab);
        tabs.scroll.scroll_to_item(tabs.active);
        tabs.open = true;
        cx.notify();
    }

    fn select_terminal(
        &mut self,
        index: usize,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile = self.terminal_profile();
        let Some(tabs) = self.terminals.profiles.get_mut(&profile) else {
            return;
        };
        if index >= tabs.items.len() {
            return;
        }
        if close {
            tabs.items.remove(index);
            if index < tabs.active || tabs.active >= tabs.items.len() {
                tabs.active = tabs.active.saturating_sub(1);
            }
        } else {
            tabs.active = index;
        }
        if let Some(tab) = tabs.items.get(tabs.active) {
            tab.read(cx).focus.clone().focus(window, cx);
            tabs.scroll.scroll_to_item(tabs.active);
        } else {
            tabs.open = false;
            self.workspace_focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn terminal_pane(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.terminal_open() {
            return None;
        }
        let tabs = self.terminals.profiles.get(&self.terminal_profile())?;
        let active = tabs.items.get(tabs.active)?.clone();
        let copy = active.clone();
        let paste = active.clone();
        let scroll = tabs.scroll.clone();
        let strip = div()
            .id("terminal-tabs")
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .on_scroll(cx.listener(move |_, event: &gpui::ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(36.));
                if delta.x == px(0.) && delta.y != px(0.) {
                    let mut offset = scroll.offset();
                    offset.x = (offset.x + delta.y).clamp(-scroll.max_offset().x, px(0.));
                    scroll.set_offset(offset);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .children(tabs.items.iter().enumerate().map(|(index, tab)| {
                let t = tab.read(cx);
                let title = t.title.clone();
                let label = format!("{} {}", tr("终端"), t.number);
                div()
                    .id(("terminal-tab", t.number))
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pr_1()
                    .h(px(25.))
                    .flex_none()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(ink(INK))
                    .hover(|s| s.bg(rgb(SELECTED)))
                    .when(index == tabs.active, |s| s.bg(rgb(SELECTED)).text_color(ink(ACCENT)))
                    .when(!title.is_empty(), |s| {
                        s.tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_terminal(index, false, window, cx)
                    }))
                    .child(svg_symbol(icons::TERMINAL, 13., if index == tabs.active { ACCENT } else { MUTED }))
                    .child(label)
                    .child(
                        icon_button("close-terminal", icons::TAB_CLOSE, tr("关闭终端")).on_click(
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.select_terminal(index, true, window, cx);
                            }),
                        ),
                    )
            }));
        Some(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .h(px(self.terminal_height(window)))
                .px_3()
                .pb_2()
                .child(self.pane_divider(Pane::Terminal, cx))
                .child(div()
                    .flex_1().min_h_0().flex().flex_col().overflow_hidden()
                    .rounded(px(12.)).border_1().border_color(rgb(0xd5e3f3))
                    .bg(self.workspace_tint(SURFACE, 0.86))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .h(px(36.))
                            .bg(self.workspace_tint(0xf4f5f7, 0.58))
                            .border_b_1().border_color(rgb(0xe6eaf2))
                            .child(strip)
                            .child(
                                icon_button("terminal-add", icons::ADD, tr("新建终端")).on_click(
                                    cx.listener(|this, _, window, cx| this.add_terminal(window, cx)),
                                ),
                            )
                            .child(
                                icon_button("terminal-copy", icons::COPY, tr("复制选区或当前屏幕"))
                                    .on_click(move |_, _, cx| copy.update(cx, |tab, cx| tab.copy(cx))),
                            )
                            .child(
                                icon_button("terminal-paste", icons::CLIPBOARD, tr("粘贴到终端"))
                                    .on_click(move |_, window, cx| {
                                        paste.update(cx, |tab, cx| {
                                            tab.focus.focus(window, cx);
                                            tab.paste_clipboard(cx);
                                        })
                                    }),
                            )
                            .child(
                                icon_button("terminal-hide", icons::CHEVRON_DOWN, tr("隐藏终端"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_terminal(window, cx)
                                    })),
                            ),
                    )
                    .child(active)),
        )
    }
}

impl Tab {
    fn apply(&mut self, event: Event) {
        match event {
            Event::Ready {
                shell,
                cwd,
                trimmed,
            } => {
                self.status = Status::Live;
                self.title = if cwd.is_empty() {
                    shell
                } else {
                    format!("{shell} · {cwd}")
                };
                let (cols, rows) = self.grid.size();
                self.grid = Terminal::new(cols, rows);
                self.selection = None;
                if trimmed {
                    self.grid
                        .feed(format!("[{}]\r\n", tr("较早的终端输出已截断")).as_bytes());
                }
            }
            Event::Output(bytes, replay) => {
                let reply = self.grid.feed(&bytes);
                if !reply.is_empty() && !replay {
                    let _ = self.input.send(Command::Input(reply));
                }
            }
            Event::Stopped(status) => self.status = status,
        }
    }
}
