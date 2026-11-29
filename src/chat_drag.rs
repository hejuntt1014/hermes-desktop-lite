use super::{
    Desktop,
    attachment_cache::{Prepared, Source, Stage},
};
use crate::{
    i18n::text as tr,
    theme::{ink, rgb},
};
use anyhow::{Context as _, Result};
use gpui::{
    App, Context, Div, Entity, Render, SharedString, Stateful, WeakEntity, Window, div, prelude::*,
    px,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{os::windows::ffi::OsStrExt, path::Path, sync::Arc, time::Duration};
use tokio::sync::watch;
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        System::{Com::IDataObject, Ole::DROPEFFECT_COPY},
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON},
            Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop},
            WindowsAndMessaging::{GetCursorPos, IsChild, WindowFromPoint},
        },
    },
    core::PCWSTR,
};

struct DragLabel {
    name: String,
    status: watch::Receiver<Stage>,
}

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let label: SharedString = match &*self.status.borrow() {
            Stage::Preparing {
                percent: Some(percent),
                ..
            } => format!("{} {percent:.0}%", tr("正在准备拖出…")).into(),
            Stage::Preparing { .. } => tr("正在准备拖出…").into(),
            _ => tr("拖到其他应用").into(),
        };
        div()
            .rounded(px(5.))
            .px_2()
            .py_1()
            .shadow_sm()
            .bg(rgb(0xffffff))
            .text_size(px(12.))
            .text_color(ink(0x353b41))
            .child(div().max_w(px(210.)).truncate().child(self.name.clone()))
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(ink(0x707983))
                    .child(label),
            )
    }
}

pub(super) fn attach(
    card: Stateful<Div>,
    desktop: &Entity<Desktop>,
    source: Source,
    app: &App,
) -> Stateful<Div> {
    let view = desktop.read(app);
    let (Some(gateway), Some(scope)) = (view.gateway.clone(), view.active_workspace_scope()) else {
        return card;
    };
    let desktop = desktop.clone();
    card.on_drag(source, move |source, _, window, app| {
        app.stop_propagation();
        let status = desktop.update(app, |view, cx| {
            let status = view.attachment_cache.prepare(
                gateway.clone(),
                scope.clone(),
                source.clone(),
                &view.runtime,
                false,
            );
            cx.notify();
            status
        });
        let label = app.new(|_| DragLabel {
            name: source.name(),
            status: status.clone(),
        });
        let gesture = label.downgrade();
        let weak = desktop.downgrade();
        window
            .spawn(app, async move |cx| {
                let mut status = status;
                loop {
                    let stage = status.borrow_and_update().clone();
                    let _ = weak.update(cx, |_, cx| cx.notify());
                    match stage {
                        Stage::Preparing { .. } => {
                            let _ = gesture.update(cx, |_, cx| cx.notify());
                            if status.changed().await.is_err() {
                                return;
                            }
                        }
                        Stage::Failed(error) => {
                            let _ = weak.update(cx, |view, cx| {
                                view.banner = Some(format!("{} · {error}", tr("拖出失败")).into());
                                cx.notify();
                            });
                            return;
                        }
                        Stage::Ready(file) => {
                            drag_when_outside(cx, gesture, weak, file).await;
                            return;
                        }
                    }
                }
            })
            .detach();
        label
    })
}

async fn drag_when_outside(
    cx: &mut gpui::AsyncWindowContext,
    gesture: WeakEntity<DragLabel>,
    desktop: WeakEntity<Desktop>,
    file: Arc<Prepared>,
) {
    loop {
        let result = cx.update(|window, app| {
            if gesture.upgrade().is_none() || !app.has_active_drag() {
                return None;
            }
            let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw()
            else {
                return None;
            };
            let owner = HWND(raw.hwnd.get() as _);
            unsafe {
                if GetCapture() != owner || GetAsyncKeyState(VK_LBUTTON.0.into()) >= 0 {
                    return None;
                }
                let mut point = POINT::default();
                GetCursorPos(&mut point).ok()?;
                let target = WindowFromPoint(point);
                if target == owner || IsChild(owner, target).as_bool() {
                    return Some(None);
                }
                app.stop_active_drag(window);
                ReleaseCapture().ok()?;
                Some(Some(owner))
            }
        });
        match result {
            Ok(Some(None)) => {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await
            }
            Ok(Some(Some(owner))) => {
                // OLE pumps window messages. Enter its modal loop with no GPUI window or app borrowed.
                if let Err(error) = shell_drag(owner, &file.path) {
                    let _ = desktop.update(cx, |view, cx| {
                        view.banner = Some(format!("{} · {error}", tr("拖出失败")).into());
                        cx.notify();
                    });
                }
                return;
            }
            _ => return,
        }
    }
}

fn shell_drag(owner: HWND, path: &Path) -> Result<()> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // GPUI initializes OLE on this window's STA. Shell supplies the standard file data formats.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        SHDoDragDrop(Some(owner), &data, None, DROPEFFECT_COPY).context("Windows drag and drop")?;
    }
    Ok(())
}
