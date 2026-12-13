//! Pre-Flight VRAM check (#915): live per-process dedicated GPU memory usage
//! via Windows PDH (`\GPU Process Memory(*)\Local Usage`, zero admin rights,
//! zero new Cargo crates) and safe `WM_CLOSE` app dismissal.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use serde::Serialize;

pub const MIN_APP_VRAM_MB: u64 = 32;
const MIB: u64 = 1024 * 1024;
const CLOSE_WAIT_MS: u32 = 2500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VramApp {
    pub pid: u32,
    pub name: String,
    pub vram_mb: u64,
    pub can_close: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VramUsage {
    pub total_used_mb: u64,
    pub apps: Vec<VramApp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseAppResult {
    pub closed: bool,
    pub message: String,
}

/// System, shell, security, and Absinth processes that must never be offered
/// for dismissal or sent `WM_CLOSE`.
const PROTECTED_NAMES: &[&str] = &[
    "system",
    "idle",
    "system idle process",
    "registry",
    "memory compression",
    "dwm.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsm.exe",
    "smss.exe",
    "svchost.exe",
    "sihost.exe",
    "fontdrvhost.exe",
    "conhost.exe",
    "runtimebroker.exe",
    "ctfmon.exe",
    "dllhost.exe",
    "taskhostw.exe",
    "spoolsv.exe",
    "audiodg.exe",
    "wudfhost.exe",
    "explorer.exe",
    "searchhost.exe",
    "searchapp.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "textinputhost.exe",
    "lockapp.exe",
    "widgets.exe",
    "applicationframehost.exe",
    "systemsettings.exe",
    "securityhealthsystray.exe",
    "securityhealthservice.exe",
    "msmpeng.exe",
    "nissrv.exe",
    "absinth.exe",
    "absinth-launcher.exe",
    "vodka.exe",
    "vodka-launcher.exe",
    "larp.exe",
    "larp-launcher.exe",
];

/// Executable image names corresponding to the running game runtime.
const GAME_PROCESS_NAMES: &[&str] = &[
    "absinth.exe",
    "vodka.exe",
    "larp.exe",
    "game_scarlett_master.exe",
];

/// Parses the decimal PID from a Windows GPU Process Memory PDH instance name
/// such as `pid_12092_luid_0x00000000_0x00010136_phys_0`.
pub(crate) fn parse_pid_from_instance(instance: &str) -> Option<u32> {
    let prefix = instance.get(..4)?;
    if !prefix.eq_ignore_ascii_case("pid_") {
        return None;
    }
    let rest = &instance[4..];
    let digits = rest.split('_').next()?;
    digits.parse::<u32>().ok()
}

/// Extracts the file basename from a full Windows path (`C:\...\App.exe` -> `App.exe`).
fn image_basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Returns `true` if `pid` equals `root_pid` or has `root_pid` as an ancestor
/// in `parent_map` (`pid -> parent_pid`), bounded against PID-reuse cycles.
pub(crate) fn is_in_process_tree(pid: u32, root_pid: u32, parent_map: &HashMap<u32, u32>) -> bool {
    if pid == root_pid {
        return true;
    }
    let mut current = pid;
    let mut visited = HashSet::new();
    for _ in 0..64 {
        if !visited.insert(current) {
            break;
        }
        let Some(&parent) = parent_map.get(&current) else {
            break;
        };
        if parent == 0 || parent == current {
            break;
        }
        if parent == root_pid {
            return true;
        }
        current = parent;
    }
    false
}

/// Returns `true` if a process name or full executable path belongs to a
/// protected Windows system/shell process or Absinth itself.
pub(crate) fn is_protected_process(
    name: &str,
    full_path: Option<&str>,
    system_root: Option<&str>,
) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    if PROTECTED_NAMES
        .iter()
        .any(|protected| trimmed.eq_ignore_ascii_case(protected))
    {
        return true;
    }
    if let (Some(path), Some(windir)) = (full_path, system_root) {
        let norm_path = path.replace('/', "\\").to_ascii_lowercase();
        let norm_root = windir
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_ascii_lowercase();
        if !norm_root.is_empty() {
            for sub in [
                "\\system32\\",
                "\\syswow64\\",
                "\\systemapps\\",
                "\\immersivecontrolpanel\\",
            ] {
                if norm_path.starts_with(&format!("{norm_root}{sub}")) {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns `true` when `expected` is absent/blank or matches `actual`
/// (ASCII case-insensitive), guarding `close_vram_app` against PID reuse.
pub(crate) fn matches_expected_name(actual: &str, expected: Option<&str>) -> bool {
    match expected.map(str::trim).filter(|s| !s.is_empty()) {
        Some(want) => actual.eq_ignore_ascii_case(want),
        None => true,
    }
}

/// Aggregates raw `(instance_name, bytes)` PDH samples into per-PID totals.
pub(crate) fn aggregate_samples<'a>(
    samples: impl IntoIterator<Item = (&'a str, i64)>,
) -> HashMap<u32, u64> {
    let mut by_pid: HashMap<u32, u64> = HashMap::new();
    for (instance, value) in samples {
        if value <= 0 {
            continue;
        }
        if let Some(pid) = parse_pid_from_instance(instance) {
            let entry = by_pid.entry(pid).or_insert(0);
            *entry = entry.saturating_add(value as u64);
        }
    }
    by_pid
}

/// Builds the final `VramUsage` payload from per-PID byte totals and resolved
/// process metadata (`pid -> (name, full_path, can_close)`).
pub(crate) fn build_vram_usage(
    by_pid: &HashMap<u32, u64>,
    my_pid: u32,
    parent_map: &HashMap<u32, u32>,
    system_root: Option<&str>,
    resolve: impl Fn(u32) -> Option<(String, Option<String>, bool)>,
) -> VramUsage {
    let total_bytes: u64 = by_pid.values().copied().fold(0, u64::saturating_add);
    let mut apps = Vec::new();
    for (&pid, &bytes) in by_pid {
        let vram_mb = bytes / MIB;
        if vram_mb < MIN_APP_VRAM_MB {
            continue;
        }
        if pid == 0 || pid == 4 || is_in_process_tree(pid, my_pid, parent_map) {
            continue;
        }
        let Some((name, full_path, can_close)) = resolve(pid) else {
            continue;
        };
        if is_protected_process(&name, full_path.as_deref(), system_root) {
            continue;
        }
        apps.push(VramApp {
            pid,
            name,
            vram_mb,
            can_close,
        });
    }
    apps.sort_by(|a, b| {
        b.vram_mb
            .cmp(&a.vram_mb)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    VramUsage {
        total_used_mb: total_bytes / MIB,
        apps,
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible,
            PostMessageW, WM_CLOSE,
        },
    };
    use windows::core::BOOL;

    type PdhHandle = *mut c_void;

    const ERROR_SUCCESS: i32 = 0;
    const PDH_MORE_DATA: i32 = 0x8000_07D2_u32 as i32;
    const PDH_FMT_LARGE: u32 = 0x0000_0400;
    const PDH_CSTATUS_VALID_DATA: u32 = 0x0000_0000;
    const PDH_CSTATUS_NEW_DATA: u32 = 0x0000_0001;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    #[repr(C)]
    pub(super) struct PdhFmtCounterValue {
        pub(super) c_status: u32,
        pub(super) large_value: i64,
    }

    #[repr(C)]
    pub(super) struct PdhFmtCounterValueItemW {
        pub(super) sz_name: *mut u16,
        pub(super) fmt_value: PdhFmtCounterValue,
    }

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "pdh")]
    unsafe extern "system" {
        fn PdhOpenQueryW(
            sz_data_source: *const u16,
            dw_user_data: usize,
            ph_query: *mut PdhHandle,
        ) -> i32;
        fn PdhAddEnglishCounterW(
            h_query: PdhHandle,
            sz_full_counter_path: *const u16,
            dw_user_data: usize,
            ph_counter: *mut PdhHandle,
        ) -> i32;
        fn PdhCollectQueryData(h_query: PdhHandle) -> i32;
        fn PdhGetFormattedCounterArrayW(
            h_counter: PdhHandle,
            dw_format: u32,
            lpdw_buffer_size: *mut u32,
            lpdw_item_count: *mut u32,
            item_buffer: *mut PdhFmtCounterValueItemW,
        ) -> i32;
        fn PdhCloseQuery(h_query: PdhHandle) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h_process: *mut c_void,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetCurrentProcessId() -> u32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn GetLastError() -> u32;
    }

    struct PdhQuery(PdhHandle);
    impl Drop for PdhQuery {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: handle opened by `PdhOpenQueryW`.
                unsafe {
                    let _ = PdhCloseQuery(self.0);
                }
            }
        }
    }

    struct OwnedHandle(*mut c_void);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: valid Win32 handle owned by this wrapper.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn utf16_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // SAFETY: PDH writes NUL-terminated UTF-16 strings inside its returned buffer.
        unsafe {
            while *ptr.add(len) != 0 && len < 4096 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }

    fn utf16_slice_until_nul(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    pub(super) struct ProcessSnapshot {
        pub(super) parents: HashMap<u32, u32>,
        pub(super) names: HashMap<u32, String>,
    }

    pub(super) fn snapshot_processes() -> ProcessSnapshot {
        let mut parents = HashMap::new();
        let mut names = HashMap::new();
        // SAFETY: read-only Toolhelp32 process snapshot, requires no elevation.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return ProcessSnapshot { parents, names };
        }
        let snap = OwnedHandle(raw);
        let mut entry = ProcessEntry32W {
            dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; 260],
        };
        // SAFETY: `entry.dw_size` is initialized to exact struct byte size.
        let mut ok = unsafe { Process32FirstW(snap.0, &mut entry) };
        while ok != 0 {
            parents.insert(entry.th32_process_id, entry.th32_parent_process_id);
            names.insert(
                entry.th32_process_id,
                utf16_slice_until_nul(&entry.sz_exe_file),
            );
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            // SAFETY: valid snapshot handle and sized entry struct.
            ok = unsafe { Process32NextW(snap.0, &mut entry) };
        }
        ProcessSnapshot { parents, names }
    }

    fn query_image_path(handle: *mut c_void) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut size = buf.len() as u32;
        // SAFETY: `buf` has capacity `size` UTF-16 code units.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
        if ok == 0 || size == 0 {
            return None;
        }
        let len = (size as usize).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn query_process_image(pid: u32) -> Option<(String, String)> {
        // SAFETY: `PROCESS_QUERY_LIMITED_INFORMATION` is read-only and non-admin.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle(raw);
        let full_path = query_image_path(handle.0)?;
        let name = image_basename(&full_path).to_owned();
        if name.is_empty() {
            return None;
        }
        Some((name, full_path))
    }

    /// Collects visible, unowned top-level windows keyed by owning PID in one
    /// `EnumWindows` pass. Filtering out invisible IME/ANGLE/helper windows
    /// prevents Chromium/Electron GPU children from short-circuiting the
    /// same-image parent walk.
    fn top_level_windows_by_pid() -> HashMap<u32, Vec<HWND>> {
        unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            if unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|owner| !owner.0.is_null()) {
                return BOOL(1);
            }
            let map = unsafe { &mut *(lparam.0 as *mut HashMap<u32, Vec<HWND>>) };
            let mut pid = 0u32;
            unsafe {
                let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid != 0 {
                map.entry(pid).or_default().push(hwnd);
            }
            BOOL(1)
        }

        let mut map: HashMap<u32, Vec<HWND>> = HashMap::new();
        // SAFETY: `map` lives for the entire synchronous `EnumWindows` call.
        let _ = unsafe { EnumWindows(Some(callback), LPARAM((&raw mut map) as isize)) };
        map
    }

    /// Finds the PID owning top-level windows to message for `pid`.
    /// Multi-process apps (Chromium / Electron) hold VRAM in a GPU child helper
    /// whose same-image parent owns the top-level window; we walk up parents
    /// strictly while the parent shares the exact same executable image name.
    fn closable_windows_for_pid(
        pid: u32,
        image_name: &str,
        my_pid: u32,
        snap: &ProcessSnapshot,
        windows: &HashMap<u32, Vec<HWND>>,
        system_root: Option<&str>,
    ) -> Vec<HWND> {
        if let Some(list) = windows.get(&pid)
            && !list.is_empty()
        {
            return list.clone();
        }
        let mut current = pid;
        let mut visited = HashSet::new();
        for _ in 0..16 {
            if !visited.insert(current) {
                break;
            }
            let Some(&parent) = snap.parents.get(&current) else {
                break;
            };
            if parent == 0
                || parent == 4
                || parent == current
                || is_in_process_tree(parent, my_pid, &snap.parents)
            {
                break;
            }
            let Some((parent_name, parent_path)) = query_process_image(parent) else {
                break;
            };
            if !parent_name.eq_ignore_ascii_case(image_name)
                || is_protected_process(&parent_name, Some(&parent_path), system_root)
            {
                break;
            }
            if let Some(list) = windows.get(&parent)
                && !list.is_empty()
            {
                return list.clone();
            }
            current = parent;
        }
        Vec::new()
    }

    fn query_pdh_gpu_local_usage() -> Result<HashMap<u32, u64>> {
        let mut raw_query: PdhHandle = std::ptr::null_mut();
        // SAFETY: opens a live PDH query handle.
        let status = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut raw_query) };
        if status != ERROR_SUCCESS {
            bail!("PdhOpenQueryW failed (0x{:08X})", status as u32);
        }
        let query = PdhQuery(raw_query);

        // `PdhAddEnglishCounterW` works on every Windows UI language.
        let path = wide_nul(r"\GPU Process Memory(*)\Local Usage");
        let mut counter: PdhHandle = std::ptr::null_mut();
        // SAFETY: `query.0` is open and `path` is NUL-terminated UTF-16.
        let status = unsafe { PdhAddEnglishCounterW(query.0, path.as_ptr(), 0, &mut counter) };
        if status != ERROR_SUCCESS {
            bail!(
                "PdhAddEnglishCounterW failed (0x{:08X})",
                status as u32
            );
        }

        // SAFETY: collects one instantaneous snapshot of `Local Usage` bytes.
        let status = unsafe { PdhCollectQueryData(query.0) };
        if status != ERROR_SUCCESS {
            bail!("PdhCollectQueryData failed (0x{:08X})", status as u32);
        }

        let mut buf_size = 0u32;
        let mut item_count = 0u32;
        let mut backing: Vec<u64> = Vec::new();
        for _ in 0..4 {
            let ptr = if backing.is_empty() {
                std::ptr::null_mut()
            } else {
                backing.as_mut_ptr().cast::<PdhFmtCounterValueItemW>()
            };
            // SAFETY: `backing` is 8-byte aligned and holds at least `buf_size` bytes.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    counter,
                    PDH_FMT_LARGE,
                    &mut buf_size,
                    &mut item_count,
                    ptr,
                )
            };
            if status == PDH_MORE_DATA {
                let words = (buf_size as usize).div_ceil(std::mem::size_of::<u64>()).max(1);
                backing.resize(words, 0);
                continue;
            }
            if status != ERROR_SUCCESS {
                bail!(
                    "PdhGetFormattedCounterArrayW failed (0x{:08X})",
                    status as u32
                );
            }
            let items = if item_count == 0 || backing.is_empty() {
                &[][..]
            } else {
                // SAFETY: `status == ERROR_SUCCESS` guarantees `item_count` initialized items.
                unsafe {
                    std::slice::from_raw_parts(
                        backing.as_ptr().cast::<PdhFmtCounterValueItemW>(),
                        item_count as usize,
                    )
                }
            };
            let mut pairs: Vec<(String, i64)> = Vec::with_capacity(items.len());
            for item in items {
                let cstatus = item.fmt_value.c_status;
                if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                    continue;
                }
                let name = utf16_ptr_to_string(item.sz_name);
                pairs.push((name, item.fmt_value.large_value));
            }
            return Ok(aggregate_samples(
                pairs.iter().map(|(name, value)| (name.as_str(), *value)),
            ));
        }
        bail!("PdhGetFormattedCounterArrayW buffer kept growing");
    }

    pub(super) fn query_vram_usage() -> Result<VramUsage> {
        let by_pid = query_pdh_gpu_local_usage()?;
        // SAFETY: reads current process ID.
        let my_pid = unsafe { GetCurrentProcessId() };
        let snap = snapshot_processes();
        let windows = top_level_windows_by_pid();
        let windir = std::env::var("WINDIR").ok();
        Ok(build_vram_usage(
            &by_pid,
            my_pid,
            &snap.parents,
            windir.as_deref(),
            |pid| {
                let (name, full_path) = query_process_image(pid)?;
                let can_close = !closable_windows_for_pid(
                    pid,
                    &name,
                    my_pid,
                    &snap,
                    &windows,
                    windir.as_deref(),
                )
                .is_empty();
                Some((name, Some(full_path), can_close))
            },
        ))
    }

    pub(super) fn close_vram_app(pid: u32, expected_name: Option<&str>) -> Result<CloseAppResult> {
        // SAFETY: reads current process ID.
        let my_pid = unsafe { GetCurrentProcessId() };
        let snap = snapshot_processes();
        if pid == 0 || pid == 4 || is_in_process_tree(pid, my_pid, &snap.parents) {
            bail!("Refusing to close a protected or launcher process.");
        }

        // Re-verify process identity and protection before touching any window.
        // SAFETY: read-only query + wait access; does NOT request PROCESS_TERMINATE.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
        if raw.is_null() {
            // SAFETY: reads last Win32 error on current thread.
            let err = unsafe { GetLastError() };
            if err == ERROR_INVALID_PARAMETER {
                return Ok(CloseAppResult {
                    closed: true,
                    message: "Process has already exited.".into(),
                });
            }
            if err == ERROR_ACCESS_DENIED {
                bail!("Cannot close a protected or elevated process.");
            }
            bail!("Could not inspect process {pid} (Windows error {err}).");
        }
        let handle = OwnedHandle(raw);
        let Some(full_path) = query_image_path(handle.0) else {
            bail!("Could not verify process identity; refusing to close.");
        };
        let name = image_basename(&full_path).to_owned();
        let windir = std::env::var("WINDIR").ok();
        if is_protected_process(&name, Some(&full_path), windir.as_deref()) {
            bail!("Refusing to close protected system process {name}.");
        }
        if !matches_expected_name(&name, expected_name) {
            let expected = expected_name.unwrap_or(&name).trim();
            return Ok(CloseAppResult {
                closed: true,
                message: format!("{expected} has already exited."),
            });
        }

        let windows = top_level_windows_by_pid();
        let hwnds = closable_windows_for_pid(
            pid,
            &name,
            my_pid,
            &snap,
            &windows,
            windir.as_deref(),
        );
        if hwnds.is_empty() {
            return Ok(CloseAppResult {
                closed: false,
                message: format!("{name} has no closable window. Close it manually."),
            });
        }

        let mut posted = 0usize;
        for hwnd in hwnds {
            // SAFETY: asynchronous WM_CLOSE request cannot hang the launcher.
            if unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok() {
                posted += 1;
            }
        }
        if posted == 0 {
            return Ok(CloseAppResult {
                closed: false,
                message: format!("Could not send a close request to {name}."),
            });
        }

        // Wait up to 2.5 seconds for graceful exit without force-killing.
        // SAFETY: `handle.0` was opened with `SYNCHRONIZE`.
        let wait = unsafe { WaitForSingleObject(handle.0, CLOSE_WAIT_MS) };
        if wait == WAIT_OBJECT_0 {
            Ok(CloseAppResult {
                closed: true,
                message: format!("Closed {name}."),
            })
        } else {
            Ok(CloseAppResult {
                closed: false,
                message: format!("Sent close request to {name}, but it is still running."),
            })
        }
    }

    pub(super) fn is_game_process_running() -> bool {
        let snap = snapshot_processes();
        snap.names.values().any(|exe| {
            GAME_PROCESS_NAMES
                .iter()
                .any(|game| exe.eq_ignore_ascii_case(game))
        })
    }
}

#[cfg(windows)]
pub fn vram_usage() -> Result<VramUsage> {
    win::query_vram_usage()
}

#[cfg(not(windows))]
pub fn vram_usage() -> Result<VramUsage> {
    Ok(VramUsage::default())
}

#[cfg(windows)]
pub fn close_vram_app(pid: u32, expected_name: Option<&str>) -> Result<CloseAppResult> {
    win::close_vram_app(pid, expected_name)
}

#[cfg(not(windows))]
pub fn close_vram_app(_pid: u32, _expected_name: Option<&str>) -> Result<CloseAppResult> {
    bail!("Closing background apps is only supported on Windows.")
}

/// Returns `true` if `absinth.exe` (or legacy `vodka.exe`/`larp.exe` or
/// `game_scarlett_master.exe`) is currently running anywhere on the system.
#[cfg(windows)]
pub(crate) fn is_game_process_running() -> bool {
    win::is_game_process_running()
}

#[cfg(not(windows))]
pub(crate) fn is_game_process_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_aggregates_pdh_gpu_process_memory_instances() {
        assert_eq!(
            parse_pid_from_instance("pid_12092_luid_0x00000000_0x00010136_phys_0"),
            Some(12092)
        );
        assert_eq!(
            parse_pid_from_instance("PID_42_luid_0x0_phys_0"),
            Some(42)
        );
        assert_eq!(parse_pid_from_instance("luid_0x00000000"), None);
        assert_eq!(parse_pid_from_instance("pid_notnum_phys_0"), None);

        let totals = aggregate_samples([
            ("pid_100_luid_0x0_phys_0", (20 * MIB) as i64),
            ("pid_100_luid_0x1_phys_0", (25 * MIB) as i64),
            ("pid_200_luid_0x0_phys_0", (31 * MIB) as i64),
            ("pid_300_luid_0x0_phys_0", (256 * MIB) as i64),
            ("pid_400_luid_0x0_phys_0", -1024),
            ("pid_400_luid_0x1_phys_0", 0),
        ]);
        assert_eq!(totals.get(&100), Some(&(45 * MIB)));
        assert_eq!(totals.get(&200), Some(&(31 * MIB)));
        assert_eq!(totals.get(&300), Some(&(256 * MIB)));
        assert_eq!(totals.get(&400), None);
    }

    #[test]
    fn protected_process_filter_blocks_system_shell_launcher_and_own_webview_tree() {
        let my_pid = 5000;
        let parents = HashMap::from([
            (5001, 5000), // direct child WebView2
            (5002, 5001), // grandchild GPU process of our WebView2
            (6000, 1000), // unrelated app
            (6001, 6000), // unrelated app's WebView2
            (7001, 7002), // synthetic cycle
            (7002, 7001),
        ]);
        assert!(is_in_process_tree(5000, my_pid, &parents));
        assert!(is_in_process_tree(5001, my_pid, &parents));
        assert!(is_in_process_tree(5002, my_pid, &parents));
        assert!(!is_in_process_tree(6000, my_pid, &parents));
        assert!(!is_in_process_tree(6001, my_pid, &parents));
        assert!(!is_in_process_tree(7001, my_pid, &parents));

        for protected in [
            "System",
            "Idle",
            "dwm.exe",
            "CSRSS.EXE",
            "wininit.exe",
            "services.exe",
            "lsass.exe",
            "svchost.exe",
            "explorer.exe",
            "SearchHost.exe",
            "ShellExperienceHost.exe",
            "StartMenuExperienceHost.exe",
            "TextInputHost.exe",
            "absinth.exe",
            "absinth-launcher.exe",
        ] {
            assert!(
                is_protected_process(protected, None, Some(r"C:\Windows")),
                "{protected} must be protected"
            );
        }
        assert!(is_protected_process(
            "customhost.exe",
            Some(r"C:\Windows\System32\customhost.exe"),
            Some(r"C:\Windows")
        ));
        assert!(!is_protected_process(
            "Discord.exe",
            Some(r"C:\Users\player\AppData\Local\Discord\app\Discord.exe"),
            Some(r"C:\Windows")
        ));

        let by_pid = HashMap::from([
            (4, 128 * MIB),    // System
            (100, 320 * MIB),  // dwm.exe
            (5002, 180 * MIB), // our own msedgewebview2.exe grandchild
            (6001, 90 * MIB),  // unrelated msedgewebview2.exe
            (8001, 512 * MIB), // chrome.exe
            (8002, 64 * MIB),  // Discord.exe
            (8003, 31 * MIB),  // below 32 MiB threshold
        ]);
        let usage = build_vram_usage(&by_pid, my_pid, &parents, Some(r"C:\Windows"), |pid| {
            match pid {
                100 => Some(("dwm.exe".into(), Some(r"C:\Windows\System32\dwm.exe".into()), true)),
                5002 => Some(("msedgewebview2.exe".into(), None, true)),
                6001 => Some(("msedgewebview2.exe".into(), Some(r"C:\Program Files\Other\msedgewebview2.exe".into()), false)),
                8001 => Some(("chrome.exe".into(), Some(r"C:\Program Files\Google\Chrome\chrome.exe".into()), true)),
                8002 => Some(("Discord.exe".into(), Some(r"C:\Users\p\Discord.exe".into()), true)),
                8003 => Some(("small.exe".into(), Some(r"C:\Users\p\small.exe".into()), true)),
                _ => None,
            }
        });
        assert_eq!(usage.total_used_mb, 128 + 320 + 180 + 90 + 512 + 64 + 31);
        assert_eq!(
            usage.apps,
            vec![
                VramApp { pid: 8001, name: "chrome.exe".into(), vram_mb: 512, can_close: true },
                VramApp { pid: 6001, name: "msedgewebview2.exe".into(), vram_mb: 90, can_close: false },
                VramApp { pid: 8002, name: "Discord.exe".into(), vram_mb: 64, can_close: true },
            ]
        );
        assert_eq!(
            serde_json::to_value(&usage).unwrap(),
            serde_json::json!({
                "totalUsedMb": 1325,
                "apps": [
                    { "pid": 8001, "name": "chrome.exe", "vramMb": 512, "canClose": true },
                    { "pid": 6001, "name": "msedgewebview2.exe", "vramMb": 90, "canClose": false },
                    { "pid": 8002, "name": "Discord.exe", "vramMb": 64, "canClose": true },
                ]
            })
        );
    }

    #[cfg(windows)]
    #[test]
    fn pdh_struct_sizes_match_windows_abi() {
        assert_eq!(std::mem::size_of::<win::PdhFmtCounterValue>(), 16);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<win::PdhFmtCounterValueItemW>(), 24);
    }

    #[cfg(windows)]
    #[test]
    fn close_vram_app_refuses_zero_system_and_self_pids() {
        assert!(close_vram_app(0, None).is_err());
        assert!(close_vram_app(4, None).is_err());
        assert!(close_vram_app(std::process::id(), None).is_err());
    }

    #[test]
    fn matches_expected_name_guards_against_recycled_pids() {
        assert!(matches_expected_name("chrome.exe", None));
        assert!(matches_expected_name("chrome.exe", Some("")));
        assert!(matches_expected_name("chrome.exe", Some("   ")));
        assert!(matches_expected_name("chrome.exe", Some("CHROME.EXE")));
        assert!(matches_expected_name("Discord.exe", Some(" discord.exe ")));
        assert!(!matches_expected_name("notepad.exe", Some("chrome.exe")));
    }

    #[cfg(windows)]
    #[test]
    fn close_vram_app_refuses_child_process_in_own_tree() {
        let mut child = crate::process::command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 5"])
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(close_vram_app(pid, Some("powershell.exe")).is_err());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(windows)]
    #[test]
    fn toolhelp_snapshot_finds_current_process() {
        let snap = win::snapshot_processes();
        let me = std::process::id();
        assert!(snap.parents.contains_key(&me), "snapshot must include current PID {me}");
        assert!(snap.names.contains_key(&me));
    }

    #[cfg(windows)]
    #[test]
    fn live_pdh_vram_query_succeeds_and_excludes_protected_processes() {
        let usage = vram_usage().expect("PDH GPU Process Memory query should succeed on Windows");
        let me = std::process::id();
        let mut prev_vram = u64::MAX;
        for app in &usage.apps {
            assert!(app.vram_mb >= MIN_APP_VRAM_MB, "under threshold: {app:?}");
            assert!(app.vram_mb <= prev_vram, "not sorted descending: {usage:?}");
            prev_vram = app.vram_mb;
            assert_ne!(app.pid, 0);
            assert_ne!(app.pid, 4);
            assert_ne!(app.pid, me);
            assert!(
                !is_protected_process(&app.name, None, None),
                "protected process leaked into apps: {app:?}"
            );
        }
    }
}
