use super::super::view::control;
use super::{Command, SELECTED, SURFACE, Status, Tab};
use crate::{
    i18n::text as tr,
    style::{ACCENT, INK, MUTED},
    theme::{code_family, ink, rgb},
};
use gpui::{
    App, Bounds, Context, ElementInputHandler, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Render, ScrollEvent, TextAlign, TextRun, UnderlineStyle, Window,
    canvas, div, fill, font, point, prelude::*, px, size,
};
use hermes_terminal::{Position, Style};

const WIDTH: f32 = 8.;
const HEIGHT: f32 = 18.;

impl Tab {
    pub(super) fn cell_bounds(&self, row: usize, col: usize, count: usize) -> Bounds<Pixels> {
        Bounds::new(
            self.bounds.origin + point(px(col as f32 * WIDTH), px(row as f32 * HEIGHT)),
            size(px(count as f32 * WIDTH), px(HEIGHT)),
        )
    }

    fn position(&self, mouse: Point<Pixels>) -> Position {
        let delta = mouse - self.bounds.origin;
        let (cols, rows) = self.grid.size();
        let col = (f32::from(delta.x) / WIDTH) as usize;
        let row = (f32::from(delta.y) / HEIGHT) as usize;
        (
            self.grid.first_line() + row.min(rows - 1),
            col.min(cols - 1),
        )
    }

    fn layout(&mut self, bounds: Bounds<Pixels>) {
        let first = self.bounds.size.width == px(0.);
        self.bounds = bounds;
        let cols = ((f32::from(bounds.size.width) / WIDTH) as usize).clamp(2, 2000);
        let rows = ((f32::from(bounds.size.height) / HEIGHT) as usize).clamp(2, 1000);
        if first || (cols, rows) != self.grid.size() {
            self.grid.resize(cols, rows);
            self.selection = None;
            let _ = self.input.send(Command::Resize((cols, rows)));
        }
    }

    fn selected(&self, row: usize, col: usize) -> bool {
        self.selection.is_some_and(|(a, b)| {
            (a.min(b)..=a.max(b)).contains(&(row + self.grid.first_line(), col))
        })
    }

    fn paint(&self, window: &mut Window, cx: &mut App) {
        for row in 0..self.grid.size().1 {
            let cells = self.grid.cells(row);
            let mut col = 0;
            while col < cells.len() {
                let start = col;
                let style = cells[start].style;
                let selected = self.selected(row, start);
                let mut text = String::new();
                let width = cells[start].width.max(1) as usize;
                // Shape adjacent cells of the same style together. A double
                // width glyph gets two columns regardless of the fallback font.
                while col < cells.len()
                    && cells[col].width.max(1) as usize == width
                    && cells[col].style == style
                    && self.selected(row, col) == selected
                {
                    cells[col].append_to(&mut text);
                    col += width;
                }
                let bounds = self.cell_bounds(row, start, col - start);
                draw_run(bounds, text, style, selected, width, window, cx);
            }
        }
        if self.status == Status::Live
            && self.focus.is_focused(window)
            && let Some((row, col)) = self.grid.cursor()
        {
            let mut bounds = self.cell_bounds(row, col, 1);
            if !self.marked.is_empty() {
                let text = self.marked.replace(['\n', '\r'], "");
                draw_run(
                    bounds,
                    text,
                    Style {
                        underline: true,
                        ..Default::default()
                    },
                    true,
                    1,
                    window,
                    cx,
                );
            }
            bounds.size.width = px(2.);
            window.paint_quad(fill(bounds, ink(ACCENT)));
        }
        if self.grid.offset() > 0 {
            let height = f32::from(self.bounds.size.height);
            let scale = height / self.grid.line_count() as f32;
            let thumb = (self.grid.size().1 as f32 * scale).max(8.);
            let top =
                self.bounds.top() + px((self.grid.first_line() as f32 * scale).min(height - thumb));
            window.paint_quad(fill(
                Bounds::new(
                    point(self.bounds.right() - px(3.), top),
                    size(px(3.), px(thumb)),
                ),
                ink(MUTED),
            ));
        }
    }
}

// Preserve ANSI hues when readable. For low contrast runs, mix toward the
// nearer readable shade of the same hue, including explicit RGB shell prompts.
fn legible(fg: gpui::Rgba, bg: gpui::Rgba) -> gpui::Rgba {
    fn luminance(color: gpui::Rgba) -> f32 {
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }
    let background = luminance(bg) + 0.05;
    let readable = |color| {
        let text = luminance(color) + 0.05;
        text.max(background) >= 4.5 * text.min(background)
    };
    if readable(fg) {
        return fg;
    }
    let end = if background > 0.229 { 0.0 } else { 1.0 };
    let mut shade = fg;
    for _ in 0..8 {
        shade.r += (end - shade.r) * 0.3;
        shade.g += (end - shade.g) * 0.3;
        shade.b += (end - shade.b) * 0.3;
        if readable(shade) {
            return shade;
        }
    }
    gpui::Rgba { r: end, g: end, b: end, a: 1. }
}

fn draw_run(
    bounds: Bounds<Pixels>,
    text: String,
    style: Style,
    selected: bool,
    width: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let mut fg = style.fg.map_or_else(|| ink(INK), gpui::rgb);
    let mut bg = style.bg.map_or_else(|| rgb(SURFACE), gpui::rgb);
    if style.inverse {
        std::mem::swap(&mut fg, &mut bg);
    }
    if selected {
        fg = ink(INK);
        bg = rgb(SELECTED);
    }
    if selected || style.inverse || style.bg.is_some() {
        window.paint_quad(fill(bounds, bg));
    }
    if !style.underline && text.trim_matches(' ').is_empty() {
        return;
    }
    if selected || style.inverse || style.fg.is_some() || style.bg.is_some() {
        fg = legible(fg, bg);
    }
    let mut face = font(code_family());
    if style.bold {
        face.weight = FontWeight::BOLD;
    }
    let run = TextRun {
        len: text.len(),
        font: face,
        color: fg.into(),
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        }),
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        text.into(),
        px(13.),
        &[run],
        Some(px(WIDTH * width as f32)),
    );
    let _ = line.paint(bounds.origin, px(HEIGHT), TextAlign::Left, None, window, cx);
}

impl Render for Tab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = cx.entity();
        let status = match self.status {
            Status::Live => None,
            Status::Connecting => Some(tr("正在连接")),
            Status::StartFailed => Some(tr("无法启动本地终端")),
            Status::Exited => Some(tr("终端已退出或过期")),
            Status::Busy => Some(tr("终端数量已达上限")),
            Status::Denied => Some(tr("网关拒绝了终端连接")),
            Status::Superseded => Some(tr("终端已在其他窗口打开")),
            Status::Disconnected => Some(tr("终端连接已断开")),
        };
        div()
            .id("terminal-surface")
            .key_context("HermesTerminal")
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .relative()
            .px_3()
            .py_2()
            .when(
                !matches!(self.status, Status::Connecting | Status::Live),
                |pane| pane.pb(px(28.)),
            )
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let pos = this.position(event.position);
                    this.anchor = Some(pos);
                    this.selection = None;
                    if event.click_count >= 2 {
                        this.selection = Some(((pos.0, 0), (pos.0, usize::MAX)));
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.dragging()
                    && let Some(start) = this.anchor
                {
                    this.selection = Some((start, this.position(event.position)));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.anchor = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.anchor = None),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.scroll_delta += f32::from(event.delta.pixel_delta(px(HEIGHT * 3.)).y) / HEIGHT;
                this.grid.scroll(this.scroll_delta as isize);
                this.scroll_delta = this.scroll_delta.fract();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        tab.update(cx, |this, cx| {
                            this.layout(bounds);
                            window.handle_input(
                                &this.focus,
                                ElementInputHandler::new(bounds, tab.clone()),
                                cx,
                            );
                            this.paint(window, cx);
                        });
                    },
                )
                .size_full(),
            )
            .children(status.map(|label| {
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .px_2()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(ink(MUTED))
                    .bg(rgb(0xf4f5f7))
                    .child(label)
                    .when(
                        matches!(self.status, Status::Disconnected | Status::Busy),
                        |bar| {
                            bar.child(control("terminal-reconnect", tr("重新连接")).on_click(
                                cx.listener(|this, _, window, cx| {
                                    if this.input.send(Command::Retry(this.grid.size())).is_ok() {
                                        this.status = Status::Connecting;
                                    }
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                }),
                            ))
                        },
                    )
            }))
    }
}
