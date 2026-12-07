//! The pet's view of the Windows desktop: visible top-level windows in
//! z-order (their real frames, not the invisible resize borders), monitor
//! work areas, and the few nudges it may give: slip behind a window, push
//! one a little, carry the cursor. Plus a little system sense: battery, CPU
//! load and what music is playing. Everything is a no-op elsewhere.

use crate::pet_world::Rect;

#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub id: isize,
    pub rect: Rect,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Power {
    pub percent: Option<u8>,
    pub charging: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NowPlaying {
    pub playing: bool,
    pub title: String,
    pub artist: String,
}

#[cfg(windows)]
mod imp {
    use super::{NowPlaying, Power, Win};
    use crate::pet_world::Rect;
    use windows_sys::Win32::{
        Foundation::{FILETIME, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO},
        },
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            Threading::GetSystemTimes,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongPtrW, GetWindowTextLengthW,
            IsIconic, IsWindow,
            IsWindowVisible, IsZoomed, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE,
            SWP_NOZORDER, SetCursorPos, SetWindowPos, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        },
    };

    fn hwnd(id: isize) -> HWND {
        id as HWND
    }

    /// The visible frame (DWM's extended bounds), falling back to nothing.
    fn frame(window: HWND) -> Option<Rect> {
        let mut rect: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: `rect` is a RECT and the size passed matches it.
        let ok = unsafe {
            DwmGetWindowAttribute(
                window,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        (ok == 0 && rect.right > rect.left && rect.bottom > rect.top).then(|| Rect {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        })
    }

    fn cloaked(window: HWND) -> bool {
        let mut value = 0u32;
        // SAFETY: a u32 out-parameter of the documented size.
        let ok = unsafe {
            DwmGetWindowAttribute(window, DWMWA_CLOAKED as u32, (&mut value as *mut u32).cast(), 4)
        };
        ok == 0 && value != 0
    }

    fn class(window: HWND) -> String {
        let mut buffer = [0u16; 64];
        // SAFETY: the buffer length is passed alongside it.
        let len = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
        String::from_utf16_lossy(&buffer[..len.max(0) as usize])
    }

    /// Whether a window counts as part of the pet's world.
    fn eligible(window: HWND, skip: &[isize]) -> Option<Win> {
        // SAFETY: read-only queries on a handle EnumWindows just gave us.
        unsafe {
            if IsWindowVisible(window) == 0 || IsIconic(window) != 0 || cloaked(window) {
                return None;
            }
            // Lite's own main window counts (she can stand on it, peek from
            // behind it); only the pet's own window is skipped.
            if skip.contains(&(window as isize)) || GetWindowTextLengthW(window) == 0 {
                return None;
            }
            let ex = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            // Click-through overlays (screen recorders, assistant overlays) are
            // invisible to the user: nothing to stand on or hide behind.
            if ex & (WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT) != 0 {
                return None;
            }
            let class = class(window);
            if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow") {
                return None;
            }
            let rect = frame(window)?;
            if rect.width() < 160. || rect.height() < 90. {
                return None;
            }
            Some(Win {
                id: window as isize,
                rect,
                maximized: IsZoomed(window) != 0,
            })
        }
    }

    pub fn windows(skip: Vec<isize>) -> Vec<Win> {
        struct State {
            skip: Vec<isize>,
            out: Vec<Win>,
        }
        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
            // SAFETY: `data` is the &mut State passed to EnumWindows below.
            let state = unsafe { &mut *(data as *mut State) };
            if let Some(win) = eligible(window, &state.skip) {
                state.out.push(win);
            }
            1
        }
        let mut state = State {
            skip,
            out: Vec::new(),
        };
        // SAFETY: the callback only touches `state`, which outlives the call.
        unsafe { EnumWindows(Some(visit), &mut state as *mut State as LPARAM) };
        state.out
    }

    /// The current frame of one window, or None once it is gone, hidden or
    /// minimised.
    pub fn window(id: isize) -> Option<Rect> {
        let window = hwnd(id);
        // SAFETY: plain queries; a stale handle just fails.
        unsafe {
            if IsWindow(window) == 0 || IsWindowVisible(window) == 0 || IsIconic(window) != 0 || cloaked(window) {
                return None;
            }
        }
        frame(window)
    }

    pub fn screens() -> Vec<(Rect, Rect)> {
        unsafe extern "system" fn visit(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
            // SAFETY: `data` is the Vec passed below; `info` is sized.
            unsafe {
                let out = &mut *(data as *mut Vec<(Rect, Rect)>);
                let mut info: MONITORINFO = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(monitor, &mut info) != 0 {
                    let rect = |r: RECT| Rect {
                        left: r.left as f32,
                        top: r.top as f32,
                        right: r.right as f32,
                        bottom: r.bottom as f32,
                    };
                    out.push((rect(info.rcWork), rect(info.rcMonitor)));
                }
            }
            1
        }
        let mut out: Vec<(Rect, Rect)> = Vec::new();
        // SAFETY: the callback only pushes into `out`.
        unsafe {
            EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(visit), &mut out as *mut _ as LPARAM)
        };
        out
    }

    fn fully_transparent(window: HWND) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetLayeredWindowAttributes, LWA_ALPHA, WS_EX_LAYERED};
        let (mut alpha, mut flags) = (0, 0);
        unsafe {
            GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_LAYERED != 0
                && GetLayeredWindowAttributes(window, std::ptr::null_mut(), &mut alpha, &mut flags) != 0
                && flags & LWA_ALPHA != 0 && alpha == 0
        }
    }

    /// Check front-to-back, ignoring the pet overlay. Even an untitled popup
    /// or a tool window that the pet cannot push can hide its hands.
    pub fn exposed(id: isize, area: Rect, skip: Vec<isize>) -> bool {
        struct Hit {
            target: HWND,
            skip: Vec<isize>,
            area: Rect,
            reached: bool,
        }
        unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
            // SAFETY: EnumWindows borrows this Hit for the synchronous call.
            let hit = unsafe { &mut *(data as *mut Hit) };
            if window == hit.target {
                hit.reached = unsafe { IsZoomed(window) == 0 };
                return 0;
            }
            if hit.skip.contains(&(window as isize)) || unsafe { IsWindowVisible(window) == 0 || IsIconic(window) != 0 } {
                return 1;
            }
            let a = hit.area;
            let mut outer: RECT = unsafe { std::mem::zeroed() };
            if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(window, &mut outer) } == 0
                || outer.right as f32 <= a.left || outer.left as f32 >= a.right
                || outer.bottom as f32 <= a.top || outer.top as f32 >= a.bottom {
                return 1;
            }
            let covered = frame(window).is_none_or(|r|
                r.left < a.right && r.right > a.left && r.top < a.bottom && r.bottom > a.top
            ) && !cloaked(window) && !fully_transparent(window);
            i32::from(!covered)
        }
        let mut hit = Hit { target: hwnd(id), skip, area, reached: false };
        unsafe { EnumWindows(Some(visit), &mut hit as *mut Hit as LPARAM) };
        hit.reached
    }

    pub fn nudge_window(id: isize, dx: f32, dy: f32) -> bool {
        let mut outer: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: GetWindowRect fills a RECT; SetWindowPos only moves.
        unsafe {
            if windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd(id), &mut outer) == 0 {
                return false;
            }
            SetWindowPos(
                hwnd(id),
                std::ptr::null_mut(),
                outer.left + dx.round() as i32,
                outer.top + dy.round() as i32,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) != 0
        }
    }

    /// Slip the pet's window just below `target` in z-order (to peek out
    /// from behind it), or back to always-on-top with `None`.
    /// The primary taskbar's window, to slip behind it.
    pub fn taskbar() -> Option<isize> {
        let class: Vec<u16> = "Shell_TrayWnd".encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated class name; no window title.
        let window = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class.as_ptr(), std::ptr::null()) };
        (!window.is_null()).then_some(window as isize)
    }

    pub fn set_cursor(x: f32, y: f32) {
        // SAFETY: moves the system cursor.
        unsafe { SetCursorPos(x.round() as i32, y.round() as i32) };
    }

    pub fn cursor() -> Option<(f32, f32)> {
        let mut point = POINT { x: 0, y: 0 };
        // SAFETY: fills a POINT.
        (unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) } != 0)
            .then_some((point.x as f32, point.y as f32))
    }

    pub fn typing_presses(previous: &mut Option<[bool; 256]>) -> usize {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_0, VK_9, VK_A, VK_BACK, VK_DELETE, VK_DIVIDE, VK_NUMPAD0,
            VK_OEM_1, VK_OEM_3, VK_OEM_4, VK_OEM_8, VK_OEM_102, VK_RETURN, VK_SPACE, VK_TAB, VK_Z,
        };
        let keys = [VK_BACK, VK_TAB, VK_RETURN, VK_SPACE, VK_DELETE, VK_OEM_102]
            .into_iter()
            .chain(VK_0..=VK_9)
            .chain(VK_A..=VK_Z)
            .chain(VK_NUMPAD0..=VK_DIVIDE)
            .chain(VK_OEM_1..=VK_OEM_3)
            .chain(VK_OEM_4..=VK_OEM_8);
        let mut current = [false; 256];
        let mut presses = 0;
        for key in keys {
            // SAFETY: reads one virtual key's state; no pointers involved.
            let state = unsafe { GetAsyncKeyState(i32::from(key)) };
            let index = usize::from(key);
            let down = state < 0;
            current[index] = down;
            // Observe a new key-down edge. A released key's press bit can
            // also catch a short tap between samples, on a best-effort basis.
            if let Some(previous) = previous.as_ref()
                && (if down { !previous[index] } else { state & 1 != 0 })
            {
                presses += 1;
            }
        }
        *previous = Some(current);
        presses
    }

    pub fn power() -> Power {
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SAFETY: fills the struct.
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return Power::default();
        }
        Power {
            percent: (status.BatteryFlag & 128 == 0 && status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent),
            charging: status.ACLineStatus == 1,
        }
    }

    /// (idle, kernel, user) CPU times in 100ns ticks.
    pub fn cpu_times() -> Option<(u64, u64, u64)> {
        let mut idle: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel = idle;
        let mut user = idle;
        // SAFETY: three FILETIME out-parameters.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let ticks = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Some((ticks(idle), ticks(kernel), ticks(user)))
    }

    /// What the system media controls say is playing (Spotify, browsers,
    /// most music players). Blocking; call off the UI thread.
    pub fn now_playing() -> Option<NowPlaying> {
        use windows::Media::Control::{
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        };
        let manager = Manager::RequestAsync().ok()?.get().ok()?;
        let session = manager.GetCurrentSession().ok()?;
        let playing = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()? == Status::Playing;
        let properties = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        Some(NowPlaying {
            playing,
            title: properties.Title().map(|text| text.to_string()).unwrap_or_default(),
            artist: properties.Artist().map(|text| text.to_string()).unwrap_or_default(),
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{NowPlaying, Power, Win};
    use crate::pet_world::Rect;

    pub fn windows(_: Vec<isize>) -> Vec<Win> {
        Vec::new()
    }
    pub fn window(_: isize) -> Option<Rect> {
        None
    }
    pub fn screens() -> Vec<(Rect, Rect)> {
        Vec::new()
    }
    pub fn exposed(_: isize, _: Rect, _: Vec<isize>) -> bool { false }
    pub fn nudge_window(_: isize, _: f32, _: f32) -> bool { false }
    pub fn taskbar() -> Option<isize> {
        None
    }
    pub fn set_cursor(_: f32, _: f32) {}
    pub fn cursor() -> Option<(f32, f32)> {
        None
    }
    pub fn typing_presses(_: &mut Option<[bool; 256]>) -> usize {
        0
    }
    pub fn power() -> Power {
        Power::default()
    }
    pub fn cpu_times() -> Option<(u64, u64, u64)> {
        None
    }
    pub fn now_playing() -> Option<NowPlaying> {
        None
    }
}

pub use imp::{cpu_times, cursor, exposed, now_playing, nudge_window, power, screens, set_cursor, taskbar, typing_presses, window, windows};

/// CPU load in [0, 1] between two `cpu_times` samples.
pub fn cpu_load(before: (u64, u64, u64), after: (u64, u64, u64)) -> f32 {
    let idle = after.0.saturating_sub(before.0) as f64;
    let total = (after.1.saturating_sub(before.1) + after.2.saturating_sub(before.2)) as f64;
    if total <= 0. {
        return 0.;
    }
    (1. - idle / total).clamp(0., 1.) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_load_is_busy_time_over_total() {
        // Kernel time includes idle time on Windows.
        assert!((cpu_load((0, 0, 0), (25, 50, 50)) - 0.75).abs() < 1e-6);
        assert_eq!(cpu_load((5, 5, 5), (5, 5, 5)), 0.);
    }
}
