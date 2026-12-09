//! Temporary presentation of the existing chat window during a desktop-control turn.
use std::{cell::Cell, mem, ptr};

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy)]
struct Routing {
    chat: HWND,
    mirror: HWND,
    thumbnail: isize,
    showing_mirror: bool,
    input_active: bool,
}

thread_local! {
    static ROUTING: Cell<Option<Routing>> = const { Cell::new(None) };
}

impl Routing {
    fn present(mut self, mirror: bool) {
        if self.showing_mirror == mirror {
            return;
        }
        self.showing_mirror = mirror;
        ROUTING.set(Some(self));
        unsafe {
            if mirror {
                // Match the chat's client pixels 1:1. GetWindowRect also
                // includes invisible resize borders on Windows.
                let mut r = RECT::default();
                GetClientRect(self.chat, &mut r);
                let mut origin = POINT::default();
                ClientToScreen(self.chat, &mut origin);
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION,
                    rcDestination: RECT {
                        left: 0,
                        top: 0,
                        right: r.right - r.left,
                        bottom: r.bottom - r.top,
                    },
                    ..Default::default()
                };
                DwmUpdateThumbnailProperties(self.thumbnail, &props);
                SetWindowPos(
                    self.mirror,
                    HWND_TOPMOST,
                    origin.x,
                    origin.y,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE,
                );
                SetWindowPos(
                    self.chat,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                SetWindowPos(
                    self.chat,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                ShowWindow(self.mirror, SW_HIDE);
            }
        }
    }
}

// Windows Ink can ignore a stroke that starts under an interactive HWND even
// with WS_EX_TRANSPARENT. During delivery the DWM visual stays above the
// canvas while the real chat sits below it. Physical buttons restore the chat.
unsafe extern "system" fn route_mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(route) = ROUTING.get()
    {
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        let injected = event.flags & LLMHF_INJECTED != 0;
        if route.input_active && injected {
            route.present(true);
        } else if route.showing_mirror
            && ((!route.input_active && !injected && msg as u32 == WM_MOUSEMOVE)
                || matches!(
                    msg as u32,
                    WM_LBUTTONDOWN
                        | WM_RBUTTONDOWN
                        | WM_MBUTTONDOWN
                        | WM_XBUTTONDOWN
                        | WM_MOUSEWHEEL
                        | WM_MOUSEHWHEEL
                ))
        {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(route.chat, &mut rect) } != 0
                && event.pt.x >= rect.left
                && event.pt.x < rect.right
                && event.pt.y >= rect.top
                && event.pt.y < rect.bottom
            {
                route.present(false);
            }
        }
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, msg, data) }
}

struct Mirror {
    hwnd: HWND,
    thumbnail: isize,
}

impl Mirror {
    fn new(chat: HWND, alpha: u8) -> Option<Self> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
                windows_sys::w!("STATIC"),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let mut mirror = Self { hwnd, thumbnail: 0 };
            if SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) == 0
                || SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0
                || DwmRegisterThumbnail(hwnd, chat, &mut mirror.thumbnail) < 0
            {
                return None;
            }
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                fSourceClientAreaOnly: 1,
                fVisible: 1,
                opacity: 255,
                ..Default::default()
            };
            (DwmUpdateThumbnailProperties(mirror.thumbnail, &props) >= 0).then_some(mirror)
        }
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        unsafe {
            if self.thumbnail != 0 {
                DwmUnregisterThumbnail(self.thumbnail);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

// Native moves deliver WM_SIZE synchronously, while the chat is borrowed by
// its device callback. Let GPUI update its viewport after the callback returns.
fn queue_layout(hwnd: HWND) {
    unsafe {
        let mut rect = RECT::default();
        if IsIconic(hwnd) == 0 && GetClientRect(hwnd, &mut rect) != 0 {
            let kind = if IsZoomed(hwnd) != 0 {
                SIZE_MAXIMIZED
            } else {
                SIZE_RESTORED
            };
            let dimensions = (rect.bottom as usize) << 16 | rect.right as usize;
            PostMessageW(hwnd, WM_SIZE, kind as WPARAM, dimensions as LPARAM);
        }
    }
}

// The full desktop has a wider minimum. Only the compact chat needs to fit
// below it; let GPUI apply its normal tracking limits everywhere else.
unsafe extern "system" fn compact_limits(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    width: usize,
) -> LRESULT {
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    if msg == WM_GETMINMAXINFO {
        let limits = unsafe { &mut *(l as *mut MINMAXINFO) };
        limits.ptMinTrackSize.x = limits.ptMinTrackSize.x.min(width as i32);
    }
    result
}

pub(crate) struct ControlPanel {
    hwnd: usize,
    hook: usize,
    mirror: Mirror,
    placement: WINDOWPLACEMENT,
    style: u32,
    affinity: u32,
    layered: Option<(u32, u8, u32)>,
    calls: usize,
}

impl ControlPanel {
    pub(crate) fn open(window: &Window, alpha: u8) -> Option<Self> {
        let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        let hwnd = raw.hwnd.get() as HWND;
        unsafe {
            let mut placement = WINDOWPLACEMENT {
                length: mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let mut monitor = MONITORINFO {
                cbSize: mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut placement) == 0
                || GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &mut monitor,
                ) == 0
            {
                return None;
            }
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let mut affinity = WDA_NONE;
            GetWindowDisplayAffinity(hwnd, &mut affinity);
            let (mut key, mut saved_alpha, mut flags) = (0, 0, 0);
            let layered = (style & WS_EX_LAYERED != 0
                && GetLayeredWindowAttributes(hwnd, &mut key, &mut saved_alpha, &mut flags) != 0)
                .then_some((key, saved_alpha, flags));
            let mirror = Mirror::new(hwnd, alpha)?;
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(route_mouse), ptr::null_mut(), 0);
            if hook.is_null() {
                return None;
            }
            let panel = Self {
                hwnd: hwnd as usize,
                hook: hook as usize,
                mirror,
                placement,
                style,
                affinity,
                layered,
                calls: 0,
            };
            SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_LAYERED) as i32);
            if SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) == 0
                || SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0
            {
                return None;
            }
            let area = monitor.rcWork;
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.;
            let margin = (12. * scale).round() as i32;
            let available = area.right - area.left;
            let width = (available * 28 / 100)
                .clamp((440. * scale) as i32, (550. * scale) as i32)
                .min(available - 2 * margin);
            if SetWindowSubclass(hwnd, Some(compact_limits), 1, width as usize) == 0 {
                return None;
            }
            if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let mut limits = MINMAXINFO::default();
            SendMessageW(
                hwnd,
                WM_GETMINMAXINFO,
                0,
                (&mut limits as *mut MINMAXINFO) as LPARAM,
            );
            let work_height = area.bottom - area.top;
            let height = (work_height * 58 / 100)
                .max(limits.ptMinTrackSize.y)
                .min(work_height);
            if SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                area.right - margin - width,
                area.top + (work_height - height) / 2,
                width,
                height,
                SWP_NOACTIVATE,
            ) == 0
            {
                return None;
            }
            queue_layout(hwnd);
            ROUTING.set(Some(Routing {
                chat: hwnd,
                mirror: panel.mirror.hwnd,
                thumbnail: panel.mirror.thumbnail,
                showing_mirror: false,
                input_active: false,
            }));
            Some(panel)
        }
    }

    pub(crate) fn set_alpha(&self, alpha: u8) {
        unsafe {
            SetLayeredWindowAttributes(self.hwnd as HWND, 0, alpha, LWA_ALPHA);
            SetLayeredWindowAttributes(self.mirror.hwnd, 0, alpha, LWA_ALPHA);
        }
    }

    pub(crate) fn begin_call(&mut self) {
        self.calls += 1;
        if self.calls == 1
            && let Some(mut route) = ROUTING.get()
        {
            route.input_active = true;
            ROUTING.set(Some(route));
            route.present(true);
        }
    }

    pub(crate) fn end_call(&mut self) {
        self.calls -= 1;
        if self.calls == 0
            && let Some(mut route) = ROUTING.get()
        {
            // Model thinking and captures leave the same visual on screen.
            // The user's pointer can now reveal the interactive chat on hover.
            route.input_active = false;
            ROUTING.set(Some(route));
        }
    }
}

impl Drop for ControlPanel {
    fn drop(&mut self) {
        let hwnd = self.hwnd as HWND;
        ROUTING.set(None);
        unsafe {
            UnhookWindowsHookEx(self.hook as HHOOK);
            if IsWindow(hwnd) == 0 {
                return;
            }
            RemoveWindowSubclass(hwnd, Some(compact_limits), 1);
            ShowWindow(self.mirror.hwnd, SW_HIDE);
            SetWindowDisplayAffinity(hwnd, self.affinity);
            if let Some((key, alpha, flags)) = self.layered {
                SetLayeredWindowAttributes(hwnd, key, alpha, flags);
            }
            let mask = WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let current = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                ((current & !mask) | (self.style & mask)) as i32,
            );
            let order = if self.style & WS_EX_TOPMOST != 0 {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            SetWindowPos(
                hwnd,
                order,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let mut placement = self.placement;
            if placement.showCmd == SW_SHOWNORMAL as u32 {
                placement.showCmd = SW_SHOWNOACTIVATE as u32;
            }
            SetWindowPlacement(hwnd, &placement);
            queue_layout(hwnd);
        }
    }
}
