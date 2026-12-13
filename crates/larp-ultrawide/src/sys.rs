//! Win32 declarations and small helpers shared by the modules.
#![allow(unsafe_code, non_snake_case, dead_code)]
use std::ffi::c_void;
use std::path::PathBuf;

pub type Hwnd = *mut c_void;
#[repr(C)] #[derive(Clone, Copy, Default)] pub struct Rect { pub l: i32, pub t: i32, pub r: i32, pub b: i32 }
#[repr(C)] pub struct Msg { pub hwnd: Hwnd, pub message: u32, pub wparam: usize, pub lparam: isize, pub time: u32, pub pt: [i32; 2] }
#[repr(C)] pub struct MonitorInfo { pub size: u32, pub monitor: Rect, pub work: Rect, pub flags: u32 }
#[repr(C)] pub struct MonitorInfoExW { pub size: u32, pub monitor: Rect, pub work: Rect, pub flags: u32, pub device: [u16; 32] }
#[cfg_attr(windows, link(name = "user32"))] // MSVC builds do not link it by default
unsafe extern "system" {
    pub fn LoadLibraryW(name: *const u16) -> *mut c_void;
    pub fn GetProcAddress(m: *mut c_void, name: *const u8) -> *mut c_void;
    pub fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    pub fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut *mut c_void) -> i32;
    pub fn GetSystemDirectoryW(buf: *mut u16, n: u32) -> u32;
    pub fn GetModuleFileNameW(m: *mut c_void, buf: *mut u16, n: u32) -> u32;
    pub fn SetEnvironmentVariableW(k: *const u16, v: *const u16) -> i32;
    pub fn VirtualAlloc(addr: *mut c_void, size: usize, ty: u32, protect: u32) -> *mut c_void;
    pub fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
    pub fn GetCurrentProcessId() -> u32;
    pub fn EnumWindows(f: unsafe extern "system" fn(Hwnd, isize) -> i32, l: isize) -> i32;
    pub fn GetWindowThreadProcessId(h: Hwnd, pid: *mut u32) -> u32;
    pub fn IsWindowVisible(h: Hwnd) -> i32;
    pub fn GetWindow(h: Hwnd, cmd: u32) -> Hwnd;
    pub fn GetWindowRect(h: Hwnd, r: *mut Rect) -> i32;
    pub fn GetWindowLongPtrW(h: Hwnd, i: i32) -> isize;
    pub fn SetWindowLongPtrW(h: Hwnd, i: i32, v: isize) -> isize;
    pub fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, hh: i32, flags: u32) -> i32;
    pub fn MonitorFromWindow(h: Hwnd, flags: u32) -> *mut c_void;
    pub fn GetMonitorInfoW(m: *mut c_void, info: *mut MonitorInfo) -> i32;
    pub fn EnumDisplayMonitors(hdc: *mut c_void, clip: *const Rect, cb: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect, isize) -> i32, data: isize) -> i32;
    pub fn GetForegroundWindow() -> Hwnd;
    pub fn GetSystemMetrics(i: i32) -> i32;
    pub fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    pub fn GetThreadDpiAwarenessContext() -> isize;
    pub fn AreDpiAwarenessContextsEqual(a: isize, b: isize) -> i32;
    pub fn ShowWindow(h: Hwnd, cmd: i32) -> i32;
    pub fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Hwnd, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> Hwnd;
    pub fn PeekMessageW(m: *mut Msg, h: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    pub fn TranslateMessage(m: *const Msg) -> i32;
    pub fn DispatchMessageW(m: *const Msg) -> isize;
}


pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The folder [`crate::start`] was given (where uw-options.ini lives).
pub static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The options folder (the upstream DLL's own folder; here the one given to [`crate::start`]).
pub fn dll_dir() -> PathBuf {
    DIR.get().cloned().unwrap_or_default()
}

/// Resolves `LARP_MONITOR` to its physical monitor rectangle (`None` when unset or `"auto"`).
/// Uses Per-Monitor DPI v2 awareness and restores the caller's DPI context on return.
pub fn requested_monitor_rect() -> Option<Rect> {
    requested_monitor_rect_with_dpi(true)
}

/// Resolves `LARP_MONITOR` in the calling thread's current DPI coordinate space
/// (for DPI-unaware window placement in `window::borderless_watcher`).
pub fn requested_monitor_rect_in_current_dpi() -> Option<Rect> {
    requested_monitor_rect_with_dpi(false)
}

fn requested_monitor_rect_with_dpi(per_monitor_v2: bool) -> Option<Rect> {
    let raw = std::env::var("LARP_MONITOR").ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("primary")
    {
        return None;
    }

    struct Entry {
        device: String,
        rect: Rect,
        primary: bool,
    }

    unsafe extern "system" fn each_monitor(
        hmon: *mut c_void,
        _hdc: *mut c_void,
        _rect: *mut Rect,
        data: isize,
    ) -> i32 {
        let mut info = MonitorInfoExW {
            size: std::mem::size_of::<MonitorInfoExW>() as u32,
            monitor: Rect::default(),
            work: Rect::default(),
            flags: 0,
            device: [0; 32],
        };
        if unsafe { GetMonitorInfoW(hmon, (&raw mut info).cast::<MonitorInfo>()) } != 0 {
            let end = info.device.iter().position(|&c| c == 0).unwrap_or(info.device.len());
            let device = String::from_utf16_lossy(&info.device[..end]);
            let list = unsafe { &mut *(data as *mut Vec<Entry>) };
            list.push(Entry { device, rect: info.monitor, primary: (info.flags & 1) != 0 });
        }
        1
    }

    const PER_MONITOR_AWARE_V2: isize = -4;
    let mut monitors: Vec<Entry> = Vec::new();
    unsafe {
        let was = if per_monitor_v2 { SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2) } else { 0 };
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            each_monitor,
            (&raw mut monitors) as isize,
        );
        if was != 0 {
            SetThreadDpiAwarenessContext(was);
        }
    }
    if monitors.is_empty() {
        return None;
    }
    let display_num = |s: &str| {
        let tail = s.trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?;
        (!tail.is_empty()).then(|| tail.parse::<u32>().ok()).flatten()
    };
    monitors.sort_by(|a, b| {
        (!a.primary)
            .cmp(&(!b.primary))
            .then_with(|| display_num(&a.device).cmp(&display_num(&b.device)))
            .then_with(|| a.device.to_ascii_lowercase().cmp(&b.device.to_ascii_lowercase()))
    });
    let primary_rect = monitors.iter().find(|m| m.primary).or_else(|| monitors.first()).map(|m| m.rect);
    if let Ok(n) = trimmed.parse::<usize>() {
        return monitors.get(n.saturating_sub(1)).map(|m| m.rect).or(primary_rect);
    }
    let norm = trimmed.replace('/', "\\");
    let stripped = norm.strip_prefix(r"\\.\").unwrap_or(&norm);
    monitors
        .iter()
        .find(|m| {
            let d = m.device.replace('/', "\\");
            d.eq_ignore_ascii_case(&norm)
                || d.strip_prefix(r"\\.\").unwrap_or(&d).eq_ignore_ascii_case(stripped)
        })
        .map(|m| m.rect)
        .or(primary_rect)
}
