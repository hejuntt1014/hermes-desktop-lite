//! Non-activating Windows screen-control signal. Keep the middle of every display
//! completely window-free so the driver's window picker still finds the target.
use std::{mem, ptr};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

#[derive(Default)]
pub(crate) struct Indicator(Vec<usize>);

impl Drop for Indicator {
    fn drop(&mut self) {
        for hwnd in self.0.drain(..) {
            unsafe {
                DestroyWindow(hwnd as HWND);
            }
        }
    }
}

unsafe extern "system" fn monitor(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> i32 {
    unsafe {
        (*(data as *mut Vec<RECT>)).push(*rect);
    }
    1
}

impl Indicator {
    pub fn show() -> Self {
        let mut monitors: Vec<RECT> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(monitor),
                &mut monitors as *mut _ as isize,
            );
        }
        let mut result = Self::default();
        for r in monitors {
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            let scale = display_scale(r.left, r.top);
            let depth = ((23. * scale).round() as i32).min(w / 2).min(h / 2);
            if depth < 1 {
                continue;
            }
            for (x, y, width, height, _) in [
                (r.left, r.top, w, depth, 0),
                (r.left, r.bottom - depth, w, depth, 1),
                (r.left, r.top + depth, depth, h - 2 * depth, 2),
                (r.right - depth, r.top + depth, depth, h - 2 * depth, 3),
            ] {
                if let Some(hwnd) = result.window(x, y, width, height, "", 0) {
                    unsafe {
                        paint(hwnd, x, y, width, height, |_, pixels| {
                            edge_pixels(pixels, width, height, x - r.left, y - r.top, w, h, depth)
                        });
                    }
                }
            }
            let label = if crate::i18n::is_english() {
                "Hermes Lite · Controlling this computer"
            } else {
                "Hermes Lite · 正在控制电脑"
            };
            let english = crate::i18n::is_english();
            let bw = ((if english { 284. } else { 236. }) * scale).round() as i32;
            let bh = (52. * scale).round() as i32;
            let x = r.left + (w - bw) / 2;
            let y = r.top + (13. * scale).round() as i32;
            if let Some(hwnd) = result.window(x, y, bw, bh, label, 0) {
                unsafe {
                    paint(hwnd, x, y, bw, bh, |dc, pixels| {
                        badge(dc, pixels, bw, bh, scale, english)
                    });
                }
            }
        }
        result
    }

    fn window(&mut self, x: i32, y: i32, w: i32, h: i32, title: &str, style: u32) -> Option<HWND> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let title: Vec<_> = title.encode_utf16().chain([0]).collect();
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                windows_sys::w!("STATIC"),
                title.as_ptr(),
                WS_POPUP | style,
                x,
                y,
                w,
                h,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            self.0.push(hwnd as usize);
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            Some(hwnd)
        }
    }
}

unsafe fn paint(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, draw: impl FnOnce(HDC, &mut [u32])) {
    unsafe {
        let dc = CreateCompatibleDC(ptr::null_mut());
        if dc.is_null() {
            return;
        }
        let mut info: BITMAPINFO = mem::zeroed();
        info.bmiHeader.biSize = mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = -h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = ptr::null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if !bmp.is_null() {
            let old = SelectObject(dc, bmp);
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<u32>(), w as usize * h as usize);
            pixels.fill(0);
            draw(dc, pixels);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            if UpdateLayeredWindow(
                hwnd,
                ptr::null_mut(),
                &POINT { x, y },
                &SIZE { cx: w, cy: h },
                dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
            {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            SelectObject(dc, old);
            DeleteObject(bmp);
        }
        DeleteDC(dc);
    }
}

fn display_scale(x: i32, y: i32) -> f32 {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let mut dpi = 96;
    let mut other = 96;
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dpi, &mut other) < 0 {
            return 1.;
        }
    }
    dpi as f32 / 96.
}

fn rgba(rgb: [f32; 3], alpha: f32) -> u32 {
    let a = alpha.clamp(0., 1.);
    let [r, g, b] = rgb.map(|v| (v * a).round() as u32);
    ((a * 255.).round() as u32) << 24 | r << 16 | g << 8 | b
}

fn edge_pixels(
    out: &mut [u32],
    w: i32,
    _h: i32,
    left: i32,
    top: i32,
    screen_w: i32,
    screen_h: i32,
    depth: i32,
) {
    for (i, p) in out.iter_mut().enumerate() {
        let x = left + i as i32 % w;
        let y = top + i as i32 / w;
        let dx = x.min(screen_w - 1 - x) as f32 / depth as f32;
        let dy = y.min(screen_h - 1 - y) as f32 / depth as f32;
        let ax = (1. - dx).max(0.).powi(3);
        let ay = (1. - dy).max(0.).powi(3);
        let t = (x as f32 / screen_w as f32 + y as f32 / screen_h as f32) * 0.5;
        *p = rgba(
            [53. + 55. * t, 185. - 66. * t, 255.],
            0.80 * (ax + ay - ax * ay),
        );
    }
}

unsafe fn badge(dc: HDC, out: &mut [u32], w: i32, h: i32, s: f32, en: bool) {
    // Draw glyph coverage into the DIB, then composite it onto the translucent surface.
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        for (label, left, weight) in [
            ("Hermes Lite", 35., 600),
            (
                if en {
                    "Controlling computer"
                } else {
                    "正在控制电脑"
                },
                127.,
                400,
            ),
        ] {
            let font = CreateFontW(
                -(13. * s).round() as i32,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                0,
                0,
                ANTIALIASED_QUALITY as u32,
                0,
                if en {
                    windows_sys::w!("Segoe UI")
                } else {
                    windows_sys::w!("Microsoft YaHei UI")
                },
            );
            let old = SelectObject(dc, font);
            let mut rect = RECT {
                left: (left * s).round() as i32,
                top: (4. * s).round() as i32,
                right: w - (8. * s) as i32,
                bottom: h - (10. * s).round() as i32,
            };
            let text: Vec<_> = label.encode_utf16().collect();
            DrawTextW(
                dc,
                text.as_ptr(),
                text.len() as i32,
                &mut rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dc, old);
            DeleteObject(font);
        }
        GdiFlush();
    }
    let width = w as f32 / s;
    for (i, p) in out.iter_mut().enumerate() {
        let glyph = (*p & 255) as f32 / 255.;
        let x = (i as i32 % w) as f32 / s + 0.5 / s;
        let y = (i as i32 / w) as f32 / s + 0.5 / s;
        let radius = 18.;
        let cx = x.clamp(8. + radius, width - 8. - radius);
        let d = ((x - cx).powi(2) + (y - 23.).powi(2)).sqrt() - radius;
        let cover = (0.5 - d * s).clamp(0., 1.);
        let shadow = 0.20 * (-(d.max(0.) / 3.8).powi(2)).exp();
        let alpha = 0.97 * cover + shadow * (1. - cover);
        let sheen = (1. - y / 43.).clamp(0., 1.);
        let rim = (1. - (-d * s).max(0.)).clamp(0., 1.);
        let glow = (-((x - 23.).powi(2) + (y - 23.).powi(2)) / 48.).exp();
        let dot = (((x - 23.).powi(2) + (y - 23.).powi(2)).sqrt() - 3.0) * s;
        let signal = (0.5 - dot).clamp(0., 1.);
        let divider =
            (1. - (x - 117.).abs() * s).clamp(0., 1.) * (9. - (y - 23.).abs()).clamp(0., 1.);
        let mut color = [
            19. + 18. * sheen + 12. * rim,
            31. + 19. * sheen + 36. * glow + 22. * rim,
            57. + 22. * sheen + 42. * glow + 37. * rim,
        ];
        for (k, v) in color.iter_mut().enumerate() {
            *v = (*v * (1. - signal) + [103., 227., 243.][k] * signal + divider * 39.)
                * (1. - glyph)
                + [238., 247., 255.][k] * glyph;
            *v = (*v * cover * 0.97 + 13. * shadow * (1. - cover)) / alpha.max(0.0001);
        }
        *p = rgba(color, alpha);
    }
}
