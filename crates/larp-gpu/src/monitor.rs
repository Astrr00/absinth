//! Display monitor enumeration and `LARP_MONITOR` resolution.
//!
//! Reads `LARP_MONITOR` (`"auto"` / unset for the primary display, a Windows
//! display device name such as `\\.\DISPLAY2` or `DISPLAY2`, or a 1-based /
//! 0-based monitor index fallback) and maps it to exact physical pixel rects
//! via `EnumDisplayMonitors` + `GetMonitorInfoW` under Per-Monitor DPI v2
//! awareness. Disconnected or unrecognized values fall back safely to the
//! primary monitor.

use std::sync::atomic::{AtomicBool, Ordering};

/// An active display monitor and its physical pixel bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Win32 `HMONITOR` handle stored as `isize` (`0` in synthetic tests).
    pub handle: isize,
    /// Windows device name from `MONITORINFOEXW::szDevice` (e.g. `\\.\DISPLAY1`).
    pub device_name: String,
    /// Full monitor rectangle `[left, top, right, bottom]` in physical pixels.
    pub monitor: [i32; 4],
    /// Work area rectangle (excluding taskbar) `[left, top, right, bottom]` in physical pixels.
    pub work: [i32; 4],
    /// Whether this display is the Windows primary monitor.
    pub primary: bool,
}

impl MonitorInfo {
    /// Monitor width in physical pixels.
    pub const fn width(&self) -> i32 {
        self.monitor[2] - self.monitor[0]
    }

    /// Monitor height in physical pixels.
    pub const fn height(&self) -> i32 {
        self.monitor[3] - self.monitor[1]
    }
}

/// Parsed form of `LARP_MONITOR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonitorSpec {
    /// Unset, empty, `"auto"`, or `"primary"`.
    Auto,
    /// Windows monitor device name (e.g. `\\.\DISPLAY2` or `DISPLAY2`).
    Device(String),
    /// Numeric fallback: `"0"` -> index 0, `"1"` -> index 0, `"2"` -> index 1, etc.
    Index { raw: usize, zero_based: usize },
}

/// Parses a `LARP_MONITOR` string.
pub fn parse_spec(raw: &str) -> MonitorSpec {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("primary")
    {
        return MonitorSpec::Auto;
    }
    if let Ok(n) = trimmed.parse::<usize>() {
        return MonitorSpec::Index {
            raw: n,
            zero_based: n.saturating_sub(1),
        };
    }
    MonitorSpec::Device(trimmed.to_owned())
}

fn device_matches(device_name: &str, query: &str) -> bool {
    let normalize = |s: &str| s.trim().replace('/', "\\");
    let dev = normalize(device_name);
    let q = normalize(query);
    if dev.eq_ignore_ascii_case(&q) {
        return true;
    }
    fn strip(s: &str) -> &str {
        s.strip_prefix(r"\\.\").unwrap_or(s)
    }
    strip(&dev).eq_ignore_ascii_case(strip(&q))
}

/// Numeric suffix of a Windows display name (`\\.\DISPLAY2` -> `Some(2)`) so
/// `DISPLAY2` sorts before `DISPLAY10`.
fn display_number(device_name: &str) -> Option<u32> {
    let tail = device_name
        .trim_end()
        .rsplit(|c: char| !c.is_ascii_digit())
        .next()?;
    if tail.is_empty() {
        return None;
    }
    tail.parse::<u32>().ok()
}

/// Sorts enumerated monitors deterministically: primary first, then by display
/// number / device name.
pub fn sort_monitors(monitors: &mut [MonitorInfo]) {
    monitors.sort_by(|a, b| {
        (!a.primary)
            .cmp(&(!b.primary))
            .then_with(|| display_number(&a.device_name).cmp(&display_number(&b.device_name)))
            .then_with(|| {
                a.device_name
                    .to_ascii_lowercase()
                    .cmp(&b.device_name.to_ascii_lowercase())
            })
    });
}

fn primary_of(monitors: &[MonitorInfo]) -> Option<&MonitorInfo> {
    monitors.iter().find(|m| m.primary).or_else(|| monitors.first())
}

/// Selects a monitor from `monitors` for `raw` (`LARP_MONITOR`).
///
/// Returns `(selected, matched_explicitly)`. When `raw` names a missing or
/// out-of-range monitor, returns `(primary_monitor, false)` so callers fall
/// back safely to the primary display.
pub fn select_from<'a>(monitors: &'a [MonitorInfo], raw: &str) -> (Option<&'a MonitorInfo>, bool) {
    match parse_spec(raw) {
        MonitorSpec::Auto => (primary_of(monitors), true),
        MonitorSpec::Device(name) => {
            if let Some(found) = monitors.iter().find(|m| device_matches(&m.device_name, &name)) {
                (Some(found), true)
            } else {
                (primary_of(monitors), false)
            }
        }
        MonitorSpec::Index { zero_based, .. } => {
            if let Some(found) = monitors.get(zero_based) {
                (Some(found), true)
            } else {
                (primary_of(monitors), false)
            }
        }
    }
}

/// Fits `(width, height)` inside `work` preserving aspect ratio if larger than
/// `work`, and centers it within `work`. Returns `(left, top, width, height)`.
pub fn center_in_work(work: [i32; 4], width: i32, height: i32) -> (i32, i32, i32, i32) {
    let (wl, wt, wr, wb) = (work[0], work[1], work[2], work[3]);
    let (aw, ah) = (wr - wl, wb - wt);
    if aw <= 0 || ah <= 0 {
        return (wl, wt, width, height);
    }
    let (w, h) = if width <= 0 || height <= 0 {
        (aw, ah)
    } else if width > aw || height > ah {
        let scale = f64::min(f64::from(aw) / f64::from(width), f64::from(ah) / f64::from(height));
        (
            ((f64::from(width) * scale) as i32).max(1),
            ((f64::from(height) * scale) as i32).max(1),
        )
    } else {
        (width, height)
    };
    let left = wl + (aw - w) / 2;
    let top = wt + (ah - h) / 2;
    (left, top, w, h)
}

/// Temporarily switches this thread to Per-Monitor v2 DPI awareness so
/// `EnumDisplayMonitors` and `GetMonitorInfoW` return exact physical pixels.
struct PerMonitorDpiGuard(isize);

impl PerMonitorDpiGuard {
    fn enter() -> Self {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SetThreadDpiAwarenessContext(context: isize) -> isize;
        }
        const PER_MONITOR_AWARE_V2: isize = -4;
        // SAFETY: updates only the calling thread's DPI context; Drop restores it.
        Self(unsafe { SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for PerMonitorDpiGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            #[link(name = "user32")]
            unsafe extern "system" {
                fn SetThreadDpiAwarenessContext(context: isize) -> isize;
            }
            // SAFETY: restores the context returned by `enter()`.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

fn enumerate_raw() -> Vec<MonitorInfo> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

    unsafe extern "system" fn callback(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `MONITORINFOEXW` starts with `MONITORINFO` and has `cbSize` set.
        let ok = unsafe { GetMonitorInfoW(hmon, (&raw mut info).cast::<MONITORINFO>()).as_bool() };
        if ok {
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let device_name = String::from_utf16_lossy(&info.szDevice[..end]);
            let m = info.monitorInfo.rcMonitor;
            let w = info.monitorInfo.rcWork;
            // SAFETY: `data` points to our local `Vec<MonitorInfo>` alive for the call.
            let list = unsafe { &mut *(data.0 as *mut Vec<MonitorInfo>) };
            list.push(MonitorInfo {
                handle: hmon.0 as isize,
                device_name,
                monitor: [m.left, m.top, m.right, m.bottom],
                work: [w.left, w.top, w.right, w.bottom],
                primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
            });
        }
        true.into()
    }

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    // SAFETY: `monitors` outlives the synchronous `EnumDisplayMonitors` call.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM((&raw mut monitors) as isize),
        )
    };
    sort_monitors(&mut monitors);
    monitors
}

/// Enumerates all active display monitors in physical pixel coordinates
/// (temporarily switching thread DPI awareness to Per-Monitor v2).
pub fn enumerate() -> Vec<MonitorInfo> {
    let _dpi = PerMonitorDpiGuard::enter();
    enumerate_raw()
}

/// Enumerates all active display monitors in the calling thread's current DPI
/// coordinate space (for DPI-unaware `CreateWindowExW` placement).
pub fn enumerate_in_current_dpi() -> Vec<MonitorInfo> {
    enumerate_raw()
}

fn resolve_requested(monitors: &[MonitorInfo], raw: &str) -> Option<MonitorInfo> {
    let (chosen, matched) = select_from(monitors, raw);
    if !matched {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                requested = %raw.trim(),
                available = monitors.len(),
                "LARP_MONITOR: target display not found or disconnected; falling back to primary monitor"
            );
        }
    }
    chosen.cloned()
}

/// Returns the monitor explicitly requested via `LARP_MONITOR` in physical
/// pixel coordinates (for callers operating under Per-Monitor DPI v2), or
/// `None` when `LARP_MONITOR` is unset, empty, or `"auto"` / `"primary"`.
///
/// If `LARP_MONITOR` specifies a disconnected or unknown monitor, logs a
/// warning once and returns the primary monitor as a safe fallback.
pub fn requested() -> Option<MonitorInfo> {
    let raw = std::env::var("LARP_MONITOR").ok()?;
    if matches!(parse_spec(&raw), MonitorSpec::Auto) {
        return None;
    }
    let monitors = enumerate();
    resolve_requested(&monitors, &raw)
}

/// Same as [`requested`], but returns monitor/work rects in the calling
/// thread's current DPI coordinate space so DPI-unaware `CreateWindowExW` calls
/// never suffer double-scaling on high-DPI or mixed-DPI desktops.
pub fn requested_in_current_dpi() -> Option<MonitorInfo> {
    let raw = std::env::var("LARP_MONITOR").ok()?;
    if matches!(parse_spec(&raw), MonitorSpec::Auto) {
        return None;
    }
    let monitors = enumerate_in_current_dpi();
    resolve_requested(&monitors, &raw)
}

/// Returns the effective target monitor: `LARP_MONITOR` when set, otherwise the
/// primary monitor.
pub fn effective() -> Option<MonitorInfo> {
    if let Some(mon) = requested() {
        return Some(mon);
    }
    let monitors = enumerate();
    primary_of(&monitors).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_monitors() -> Vec<MonitorInfo> {
        let mut list = vec![
            MonitorInfo {
                handle: 200,
                device_name: r"\\.\DISPLAY2".into(),
                monitor: [3440, 357, 5360, 1437],
                work: [3440, 357, 5360, 1389],
                primary: false,
            },
            MonitorInfo {
                handle: 100,
                device_name: r"\\.\DISPLAY1".into(),
                monitor: [0, 0, 3440, 1440],
                work: [0, 0, 3440, 1392],
                primary: true,
            },
            MonitorInfo {
                handle: 300,
                device_name: r"\\.\DISPLAY10".into(),
                monitor: [-1920, 0, 0, 1080],
                work: [-1920, 0, 0, 1032],
                primary: false,
            },
        ];
        sort_monitors(&mut list);
        list
    }

    #[test]
    fn sort_puts_primary_first_and_orders_display_numbers_naturally() {
        let monitors = sample_monitors();
        let names: Vec<&str> = monitors.iter().map(|m| m.device_name.as_str()).collect();
        assert_eq!(names, [r"\\.\DISPLAY1", r"\\.\DISPLAY2", r"\\.\DISPLAY10"]);
    }

    #[test]
    fn parse_and_select_match_device_names_indices_and_fallback_cleanly() {
        let monitors = sample_monitors();

        // Auto / empty / primary -> primary monitor.
        for raw in ["", "   ", "auto", "AUTO", "primary"] {
            assert_eq!(parse_spec(raw), MonitorSpec::Auto);
            let (m, exact) = select_from(&monitors, raw);
            assert!(exact, "{raw}");
            assert_eq!(m.unwrap().device_name, r"\\.\DISPLAY1");
        }

        // Exact device name (case-insensitive, trimmed, short name, forward slashes).
        for raw in [r"\\.\DISPLAY2", r" \\.\display2 ", "DISPLAY2", "display2", "//./DISPLAY2"] {
            let (m, exact) = select_from(&monitors, raw);
            assert!(exact, "{raw}");
            assert_eq!(m.unwrap().device_name, r"\\.\DISPLAY2");
        }

        // 0-based "0" and 1-based "1" -> first (primary), "2" -> second, "3" -> third.
        assert_eq!(select_from(&monitors, "0"), (Some(&monitors[0]), true));
        assert_eq!(select_from(&monitors, "1"), (Some(&monitors[0]), true));
        assert_eq!(select_from(&monitors, "2"), (Some(&monitors[1]), true));
        assert_eq!(select_from(&monitors, "3"), (Some(&monitors[2]), true));

        // Disconnected device or out-of-range index falls back to primary with exact=false.
        for missing in [r"\\.\DISPLAY9", "DISPLAY99", "4", "99", "not-a-monitor"] {
            let (m, exact) = select_from(&monitors, missing);
            assert!(!exact, "{missing}");
            assert_eq!(m.unwrap().device_name, r"\\.\DISPLAY1");
        }

        // Empty monitor list returns None safely.
        assert_eq!(select_from(&[], r"\\.\DISPLAY1"), (None, false));
    }

    #[test]
    fn center_in_work_fits_oversized_and_centers_normal_windows() {
        let work = [3440, 357, 5360, 1389]; // 1920 x 1032
        // Window fits cleanly -> keep exact size, centered in secondary monitor work area.
        assert_eq!(center_in_work(work, 1280, 720), (3440 + 320, 357 + 156, 1280, 720));
        // Oversized 4K window on 1080p work area -> scaled proportionally to fit 1032 height.
        let (x, y, w, h) = center_in_work(work, 3840, 2160);
        assert!(w <= 1920 && h <= 1032);
        assert!(x >= work[0] && x + w <= work[2]);
        assert!(y >= work[1] && y + h <= work[3]);
    }

    #[test]
    fn live_windows_enumeration_finds_at_least_one_monitor_with_positive_bounds() {
        let monitors = enumerate();
        assert!(!monitors.is_empty(), "expected at least one active Windows display");
        assert!(monitors[0].primary);
        for m in &monitors {
            assert!(m.width() > 0 && m.height() > 0, "invalid rect for {}", m.device_name);
            assert!(!m.device_name.is_empty());
        }
    }
}
