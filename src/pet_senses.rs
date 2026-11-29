//! What the pet can notice about its owner's desktop: the focused window,
//! how long since the last input, whether something runs full screen, and an
//! occasional downscaled screenshot. Windows only; elsewhere the pet simply
//! notices nothing.

use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    pub title: String,
    /// Executable name without extension, e.g. `Code` or `chrome`.
    pub app: String,
    /// The window covers its whole monitor (games, videos, presentations).
    pub fullscreen: bool,
}

/// Apps whose windows the pet never looks at or reports, whatever the
/// owner's settings: password managers and the like.
const PRIVATE_APPS: [&str; 10] = [
    "1password", "keepass", "keepassxc", "bitwarden", "lastpass", "dashlane",
    "credentialuibroker", "consent", "logonui", "lockapp",
];
/// Window titles that suggest private browsing or banking.
const PRIVATE_TITLES: [&str; 9] = [
    "inprivate", "incognito", "隐身", "无痕", "private browsing", "网上银行", "online banking", "密码", "password",
];

impl Focus {
    /// Whether the pet should look away from this window entirely.
    pub fn private(&self) -> bool {
        let app = self.app.to_lowercase();
        let title = self.title.to_lowercase();
        PRIVATE_APPS.iter().any(|name| app == *name)
            || PRIVATE_TITLES.iter().any(|needle| title.contains(needle))
    }

    /// One line for the brain: "Code · pet_view.rs - hermes".
    pub fn describe(&self) -> String {
        let title: String = self.title.chars().take(90).collect();
        match (self.app.is_empty(), title.is_empty()) {
            (true, _) => title,
            (false, true) => self.app.clone(),
            (false, false) => format!("{} · {}", self.app, title),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Focus;
    use std::path::PathBuf;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HWND, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC,
            SRCCOPY, SelectObject,
        },
        System::{
            SystemInformation::GetTickCount,
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{
                GetForegroundWindow, GetSystemMetrics, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
                SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
            },
        },
    };

    pub fn last_input_tick() -> Option<u32> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a properly sized LASTINPUTINFO.
        (unsafe { GetLastInputInfo(&mut info) } != 0).then_some(info.dwTime)
    }

    pub fn idle_secs() -> u64 {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a properly sized LASTINPUTINFO.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return 0;
        }
        let now = unsafe { GetTickCount() };
        u64::from(now.wrapping_sub(info.dwTime)) / 1000
    }

    fn process_name(window: HWND) -> String {
        let mut pid = 0u32;
        // SAFETY: plain Win32 queries on a window handle and a process id;
        // the process handle is closed below.
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            if pid == 0 {
                return String::new();
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return String::new();
            }
            let mut buffer = [0u16; 520];
            let mut len = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut len);
            CloseHandle(process);
            if ok == 0 {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buffer[..len as usize]);
            let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
            file.strip_suffix(".exe")
                .or_else(|| file.strip_suffix(".EXE"))
                .unwrap_or(file)
                .to_owned()
        }
    }

    pub fn focus() -> Option<Focus> {
        // SAFETY: read-only Win32 queries; buffers are sized as declared.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            let mut buffer = [0u16; 512];
            let len = GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32);
            let title = String::from_utf16_lossy(&buffer[..len.max(0) as usize]);
            let mut rect: RECT = std::mem::zeroed();
            let mut fullscreen = false;
            if GetWindowRect(window, &mut rect) != 0 {
                let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                let mut info: MONITORINFO = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(monitor, &mut info) != 0 {
                    let screen = info.rcMonitor;
                    fullscreen = rect.left <= screen.left
                        && rect.top <= screen.top
                        && rect.right >= screen.right
                        && rect.bottom >= screen.bottom
                        // The desktop itself and the shell span the screen too.
                        && !title.is_empty();
                }
            }
            Some(Focus {
                title,
                app: process_name(window),
                fullscreen,
            })
        }
    }

    /// Capture the whole virtual screen, downscaled so its long side is at
    /// most `max_side`, into a PNG under the temp directory.
    pub fn screenshot(max_side: u32) -> anyhow::Result<(PathBuf, u64)> {
        // SAFETY: standard GDI capture; every DC and bitmap created here is
        // released before returning.
        let (width, height, bgra) = unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            anyhow::ensure!(width > 0 && height > 0, "no screen");
            let screen = GetDC(std::ptr::null_mut());
            anyhow::ensure!(!screen.is_null(), "no screen DC");
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let previous = SelectObject(memory, bitmap);
            let copied = BitBlt(memory, 0, 0, width, height, screen, x, y, SRCCOPY | CAPTUREBLT);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let lines = GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                pixels.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS,
            );
            SelectObject(memory, previous);
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(std::ptr::null_mut(), screen);
            anyhow::ensure!(copied != 0 && lines == height, "screen capture failed");
            (width as u32, height as u32, pixels)
        };
        let mut rgba = bgra;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        let image = image::RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| anyhow::anyhow!("bad capture"))?;
        let scale = (max_side as f32 / width.max(height) as f32).min(1.);
        let image = if scale < 1. {
            image::imageops::resize(
                &image,
                ((width as f32 * scale).round() as u32).max(1),
                ((height as f32 * scale).round() as u32).max(1),
                image::imageops::FilterType::Triangle,
            )
        } else {
            image
        };
        let fingerprint = super::fingerprint(&image);
        let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
        let path = std::env::temp_dir().join(format!(
            "hermes-pet-glance-{}.jpg",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 72).encode_image(&rgb)?;
        Ok((path, fingerprint))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Focus;
    use std::path::PathBuf;

    pub fn idle_secs() -> u64 {
        0
    }

    pub fn last_input_tick() -> Option<u32> {
        None
    }

    pub fn focus() -> Option<Focus> {
        None
    }

    pub fn screenshot(_: u32) -> anyhow::Result<(PathBuf, u64)> {
        anyhow::bail!("screenshots are only supported on Windows")
    }
}

/// This computer's name, to tell one device's pet brain from another's.
pub fn device_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|name| !name.trim().is_empty()))
        .unwrap_or_else(|| "Lite".to_owned())
}

/// The system tick of the last keyboard or mouse input (moves on every input).
pub fn last_input_tick() -> Option<u32> {
    imp::last_input_tick()
}

/// Seconds since the owner last touched the keyboard or mouse.
pub fn idle_secs() -> u64 {
    imp::idle_secs()
}

pub fn focus() -> Option<Focus> {
    imp::focus()
}

/// A downscaled capture of the whole screen as a JPEG, with its fingerprint.
pub fn screenshot(max_side: u32) -> anyhow::Result<(PathBuf, u64)> {
    imp::screenshot(max_side)
}

/// Average-hash of an image: 64 bits, one per cell of an 8×8 grey thumbnail,
/// set where the cell is brighter than the mean. Near-identical screens
/// differ in only a few bits.
pub fn fingerprint(image: &image::RgbaImage) -> u64 {
    let small = image::imageops::resize(image, 8, 8, image::imageops::FilterType::Triangle);
    let grey: Vec<u32> = small
        .pixels()
        .map(|pixel| (u32::from(pixel[0]) * 3 + u32::from(pixel[1]) * 6 + u32::from(pixel[2])) / 10)
        .collect();
    let mean = grey.iter().sum::<u32>() / grey.len().max(1) as u32;
    grey.iter().enumerate().fold(0u64, |bits, (index, value)| if *value > mean { bits | 1 << index } else { bits })
}

/// How many fingerprint bits differ.
pub fn difference(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Glances older than this are removed from the temp directory.
pub fn sweep_old_glances() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("hermes-pet-glance-")
            && entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|at| at < old)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_windows_are_never_reported() {
        let focus = |app: &str, title: &str| Focus {
            app: app.into(),
            title: title.into(),
            fullscreen: false,
        };
        assert!(focus("KeePassXC", "vault").private());
        assert!(focus("msedge", "New InPrivate tab - Microsoft Edge").private());
        assert!(focus("chrome", "招商银行 网上银行").private());
        assert!(!focus("Code", "pet_view.rs - hermes").private());
    }

    /// Real capture on this machine: run with `cargo test -- --ignored glance`.
    #[test]
    #[ignore]
    fn glance_captures_the_screen() {
        let (path, _) = screenshot(1280).unwrap();
        let image = image::open(&path).unwrap().into_rgb8();
        assert!(image.width().max(image.height()) <= 1280);
        println!("{} {:?} idle={} focus={:?}", path.display(), image.dimensions(), idle_secs(), focus());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn fingerprints_tell_a_changed_screen_from_the_same_one() {
        let mut screen = image::RgbaImage::from_pixel(160, 100, image::Rgba([240, 240, 240, 255]));
        for y in 0..50 {
            for x in 0..80 {
                screen.put_pixel(x, y, image::Rgba([20, 30, 40, 255]));
            }
        }
        let base = fingerprint(&screen);
        let mut cursor_moved = screen.clone();
        cursor_moved.put_pixel(120, 70, image::Rgba([0, 0, 0, 255]));
        assert!(difference(base, fingerprint(&cursor_moved)) <= 2);
        let other = image::RgbaImage::from_fn(160, 100, |x, _| if x > 80 { image::Rgba([10, 10, 10, 255]) } else { image::Rgba([250, 250, 250, 255]) });
        assert!(difference(base, fingerprint(&other)) > 10);
    }

    #[test]
    fn descriptions_are_short() {
        let focus = Focus {
            app: "Code".into(),
            title: "x".repeat(300),
            fullscreen: false,
        };
        assert!(focus.describe().chars().count() < 100);
    }}
