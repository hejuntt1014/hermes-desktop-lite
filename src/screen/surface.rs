//! Keep high-frequency repaint and input local to the mounted Screen pane.
use super::{
    Desktop, Op, Viewer, eviction_retry,
    rfb::{self, Input},
};
use crate::{i18n::text as tr, style::MUTED, theme::ink};
use gpui::{
    Bounds, Context, DevicePixels, Entity, FocusHandle, KeyUpEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    Pixels, Point, Render, RenderImage, ScaledPixels, ScrollEvent, Size, Subscription, Task,
    Window, div, img, prelude::*, px,
};
use std::{collections::HashMap, sync::Arc, time::Instant};
use tokio::{runtime::Handle, sync::mpsc};

pub(in crate::app) struct Surface {
    frame: Option<(Arc<RenderImage>, Entity<()>)>,
    painted: Option<PaintedFrame>,
    interactive: bool,
    input: mpsc::Sender<Input>,
    buttons: u8,
    pointer: (u16, u16),
    pressed: HashMap<String, u32>,
    modifiers: Modifiers,
    pub(super) focus: FocusHandle,
    _keys: Subscription,
    _output: Task<()>,
    watching_focus: bool,
}

impl Surface {
    pub(super) fn connect(
        profile: String,
        evictions: u8,
        url: url::Url,
        runtime: &Handle,
        cx: &mut Context<Desktop>,
    ) -> Entity<Self> {
        let (send, input) = mpsc::channel(256);
        let (frames, mut recv) = mpsc::channel(1);
        let dialed = Instant::now();
        let stream = runtime.spawn(rfb::run(url, input, frames));
        let desktop = cx.weak_entity();
        cx.new(|cx: &mut Context<Self>| {
            let output = cx.spawn(async move |view, cx| {
                let mut first = true;
                while let Some(image) = recv.recv().await {
                    if view
                        .update(cx, |this, cx| {
                            let lifetime = crate::media::image_lifetime(image.clone(), cx);
                            this.frame = Some((image, lifetime));
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    if first {
                        first = false;
                        // Enable Take control only once RFB is ready for input.
                        let _ = desktop.update(cx, |_, cx| cx.notify());
                    }
                }
                let code = stream.await.ok().flatten();
                let _ = desktop.update(cx, |this, cx| {
                    if let Some(screen) = this.agents.screens.entries.get_mut(&profile)
                        && let Some(Viewer::Live {
                            surface: active, ..
                        }) = &screen.viewer
                        && active.entity_id() == view.entity_id()
                    {
                        let error = if code == Some(4000) {
                            tr("其他用户已接管屏幕")
                        } else {
                            tr("连接已断开")
                        };
                        screen.viewer = Some(Viewer::Failed(error.into()));
                        if let Some(attempt) = eviction_retry(code, dialed.elapsed(), evictions) {
                            // A new ticket and viewer identity always start in watch mode.
                            this.request_screen(&profile, Op::Observe, attempt);
                        }
                        cx.notify();
                    }
                });
            });
            let focus = cx.focus_handle();
            let surface = cx.weak_entity();
            let target = focus.clone();
            let keys = cx.intercept_keystrokes(move |event, window, cx| {
                if target.is_focused(window)
                    && event
                        .context_stack
                        .iter()
                        .any(|ctx| ctx.contains("HermesScreen"))
                {
                    let _ = surface.update(cx, |this, cx| {
                        if this.interactive
                            && let Some(symbol) = keysym(&event.keystroke)
                        {
                            this.modifiers(event.keystroke.modifiers);
                            this.pressed.insert(event.keystroke.key.clone(), symbol);
                            this.send(Input::Key(symbol, true));
                            cx.stop_propagation();
                            window.prevent_default();
                        }
                    });
                }
            });
            Self {
                frame: None,
                painted: None,
                interactive: false,
                input: send,
                buttons: 0,
                pointer: (0, 0),
                pressed: HashMap::new(),
                modifiers: Modifiers::default(),
                focus,
                _keys: keys,
                _output: output,
                watching_focus: false,
            }
        })
    }

    pub fn ready(&self) -> bool {
        self.frame.is_some() && !self.input.is_closed()
    }

    pub(super) fn sync_input(&mut self, allowed: bool, cx: &mut Context<Self>) {
        if allowed != self.interactive {
            self.interactive = allowed;
            self.buttons = 0;
            self.pressed.clear();
            self.modifiers = Modifiers::default();
            cx.notify();
        }
    }

    fn send(&self, input: Input) {
        if self.interactive && self.frame.is_some() {
            let _ = self.input.try_send(input);
        }
    }

    fn modifiers(&mut self, next: Modifiers) {
        let prev = self.modifiers;
        for (old, new, symbol) in [
            (prev.shift, next.shift, 0xffe1),
            (prev.control, next.control, 0xffe3),
            (prev.alt, next.alt, 0xffe9),
            (prev.platform, next.platform, 0xffeb),
        ] {
            if old != new {
                self.send(Input::Key(symbol, new));
            }
        }
        self.modifiers = next;
    }

    pub(super) fn reset_input(&mut self) {
        for (_, symbol) in self.pressed.drain() {
            let _ = self.input.try_send(Input::Key(symbol, false));
        }
        self.modifiers(Modifiers::default());
        if self.buttons != 0 {
            self.buttons = 0;
            self.send(Input::Pointer(self.pointer.0, self.pointer.1, 0));
        }
    }

    fn position(&mut self, pos: Point<Pixels>) -> Option<(u16, u16)> {
        self.pointer = self.painted.as_ref()?.remote_position(pos)?;
        Some(self.pointer)
    }

    fn release(&mut self, event: &MouseUpEvent) {
        let mask = button_mask(event.button);
        if self.buttons & mask != 0 {
            // End a drag released over a bar without moving the remote pointer.
            let (x, y) = self.position(event.position).unwrap_or(self.pointer);
            self.buttons &= !mask;
            self.send(Input::Pointer(x, y, self.buttons));
        }
    }
}

impl Render for Surface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut pane = div();
        if self.interactive
            && let Some((image, _)) = &self.frame
        {
            let view = cx.weak_entity();
            let framebuffer = image.size(0);
            pane = pane.on_children_prepainted(move |children, window, cx| {
                // Img's intrinsic aspect ratio can make it taller than the pane.
                // Use its layout and the framebuffer from this same render.
                let painted = children.first().map(|&bounds| {
                    PaintedFrame::new(
                        bounds,
                        window.content_mask().bounds,
                        framebuffer,
                        window.scale_factor(),
                    )
                });
                let _ = view.update(cx, |this, _| this.painted = painted);
            });
        }
        let mut pane = pane
            .id("screen-surface")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden();
        let Some((image, _)) = &self.frame else {
            return pane
                .flex()
                .items_center()
                .justify_center()
                .text_color(ink(MUTED))
                .child(tr("正在连接"));
        };
        pane = pane.child(
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain),
        );
        if !self.interactive {
            return pane;
        }
        if !self.watching_focus {
            cx.on_blur(&self.focus, window, |this, _, _| this.reset_input())
                .detach();
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() {
                    this.reset_input();
                }
            })
            .detach();
            self.watching_focus = true;
        }
        pane = pane
            .key_context("HermesScreen")
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                if let Some((x, y)) = this.position(event.position) {
                    this.focus.focus(window, cx);
                    this.modifiers(event.modifiers);
                    this.buttons |= button_mask(event.button);
                    this.send(Input::Pointer(x, y, this.buttons));
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                if this.input.capacity() > 16
                    && let Some((x, y)) = this.position(event.position)
                {
                    this.send(Input::Pointer(x, y, this.buttons));
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if let Some((x, y)) = this.position(event.position) {
                    let dy = event.delta.pixel_delta(px(32.)).y;
                    if dy != px(0.) {
                        let wheel = if dy > px(0.) { 8 } else { 16 };
                        this.send(Input::Pointer(x, y, this.buttons | wheel));
                        this.send(Input::Pointer(x, y, this.buttons));
                    }
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if let Some(symbol) = this.pressed.remove(&event.keystroke.key) {
                    this.send(Input::Key(symbol, false));
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(
                cx.listener(|this, event: &ModifiersChangedEvent, window, _| {
                    if this.focus.is_focused(window) {
                        this.modifiers(event.modifiers);
                    }
                }),
            );
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            pane = pane
                .on_mouse_up(button, cx.listener(|this, event, _, _| this.release(event)))
                .on_mouse_up_out(button, cx.listener(|this, event, _, _| this.release(event)));
        }
        pane
    }
}

struct PaintedFrame {
    bounds: Bounds<ScaledPixels>,
    visible: Bounds<ScaledPixels>,
    framebuffer: Size<DevicePixels>,
    scale: f32,
}

impl PaintedFrame {
    fn new(
        image: Bounds<Pixels>,
        clip: Bounds<Pixels>,
        framebuffer: Size<DevicePixels>,
        scale: f32,
    ) -> Self {
        let fit = ObjectFit::Contain.get_bounds(image, framebuffer);
        // Window::paint_image snaps each fitted edge to a device pixel,
        // rounding half pixels toward zero. Keep events in that space too.
        let snap = |p: Point<Pixels>| {
            p.scale(scale)
                .map(|v| ScaledPixels((v.0.abs() - 0.5).ceil().copysign(v.0)))
        };
        let bounds = Bounds::from_corners(snap(fit.origin), snap(fit.bottom_right()));
        Self {
            bounds,
            visible: bounds.intersect(&clip.scale(scale)),
            framebuffer,
            scale,
        }
    }

    fn remote_position(&self, pos: Point<Pixels>) -> Option<(u16, u16)> {
        // Clipping limits hit testing, but never rescales the image.
        let pos = pos.scale(self.scale);
        if !self.visible.contains(&pos) {
            return None;
        }
        let offset = pos - self.bounds.origin;
        let coordinate = |fraction: f32, length: DevicePixels| {
            ((fraction * length.0 as f32) as u16).min(length.0 as u16 - 1)
        };
        Some((
            coordinate(offset.x / self.bounds.size.width, self.framebuffer.width),
            coordinate(offset.y / self.bounds.size.height, self.framebuffer.height),
        ))
    }
}

fn button_mask(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        _ => 0,
    }
}

fn keysym(key: &Keystroke) -> Option<u32> {
    Some(match key.key.as_str() {
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" | "return" => 0xff0d,
        "escape" => 0xff1b,
        "space" => 0x20,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "insert" => 0xff63,
        "delete" => 0xffff,
        k if k.starts_with('f') && k.len() > 1 => {
            let n = k[1..].parse::<u32>().ok()?;
            (1..=24).contains(&n).then(|| 0xffbd + n)?
        }
        k => {
            let text = key
                .key_char
                .as_deref()
                .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                .unwrap_or(k);
            let mut chars = text.chars();
            let ch = chars.next()?;
            if chars.next().is_some() || ch.is_control() {
                return None;
            }
            if ch as u32 <= 255 {
                ch as u32
            } else {
                0x01000000 | ch as u32
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn pointer_ignores_bars_on_both_axes_at_each_scale() {
        for scale in [1_f32, 1.5] {
            let logical = |x, y| point(px(x / scale), px(y / scale));
            let bounds = Bounds::from_corners(logical(20., 30.), logical(420., 430.));
            let frame = |w, h| {
                PaintedFrame::new(
                    bounds,
                    bounds,
                    size(DevicePixels(w), DevicePixels(h)),
                    scale,
                )
            };
            let wide = frame(800, 400);
            let at = |x, y| wide.remote_position(logical(x, y));
            assert_eq!(at(220., 129.), None);
            assert_eq!(at(20., 130.), Some((0, 0)));
            assert_eq!(at(220., 230.), Some((400, 200)));
            assert_eq!(at(419.9, 329.9), Some((799, 399)));
            assert_eq!(at(220., 330.), None);

            let tall = frame(400, 800);
            let at = |x, y| tall.remote_position(logical(x, y));
            assert_eq!(at(119., 230.), None);
            assert_eq!(at(120., 30.), Some((0, 0)));
            assert_eq!(at(220., 230.), Some((200, 400)));
            assert_eq!(at(319.9, 429.9), Some((399, 799)));
            assert_eq!(at(320., 230.), None);
        }
    }

    #[test]
    fn measured_points_follow_the_full_image_even_when_the_pane_clips_it() {
        let scale = 1.5_f32;
        let logical = |x, y| point(px(x / scale), px(y / scale));
        let pane = Bounds::from_corners(logical(24., 150.), logical(2374., 1428.));
        // The 1440x900 image at 2350 device pixels wide extends below the pane.
        let image = Bounds::from_corners(pane.origin, logical(2374., 1619.));
        let framebuffer = size(DevicePixels(1440), DevicePixels(900));
        let frame = PaintedFrame::new(image, pane, framebuffer, scale);
        for (x, y, expected) in [(400., 400., (230, 153)), (1800., 1200., (1088, 643))] {
            let (u, v) = frame.remote_position(logical(x, y)).unwrap();
            assert_eq!((u, v), expected);
            // Project the RFB pixel back onto the painted desktop in device pixels.
            assert!((24. + f32::from(u) * 2350. / 1440. - x).abs() < 1.);
            assert!((150. + f32::from(v) * 1469. / 900. - y).abs() < 1.);
        }
        assert_eq!(frame.remote_position(logical(1200., 1450.)), None);
    }

    #[test]
    fn keysyms_cover_navigation_function_keys_and_unicode() {
        let key = |name: &str, text: Option<&str>| {
            keysym(&Keystroke {
                key: name.into(),
                key_char: text.map(str::to_owned),
                ..Default::default()
            })
        };
        assert_eq!(key("up", None), Some(0xff52));
        assert_eq!(key("f12", None), Some(0xffc9));
        assert_eq!(key("a", Some("A")), Some(65));
        assert_eq!(key("a", Some("中")), Some(0x01004e2d));
        assert_eq!(key("unknown", None), None);
    }
}
