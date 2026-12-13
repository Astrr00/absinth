//! Low-overhead background GPU & CPU temperature sampler for the F9 overlay.
//!
//! Uses only dynamically loaded Windows DLLs (`nvml.dll`, `gdi32.dll` D3DKMT,
//! `atiadlxx.dll`, `pdh.dll`) via raw `LoadLibraryW` / `GetProcAddress` FFI so
//! zero extra Cargo crates are needed and missing vendor DLLs degrade cleanly.
//!
//! Sampling runs on a dedicated low-priority thread at ~1 Hz only while the F9
//! performance overlay is visible, publishing the latest readings into a single
//! `AtomicU32` so the present and panel-building paths never block.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// Latest sampled temperatures in whole degrees Celsius (`None` when unavailable
/// or filtered as an implausible/stubbed sensor reading).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Readings {
    pub(crate) gpu_c: Option<u32>,
    pub(crate) cpu_c: Option<u32>,
}

/// Threshold (Celsius) above which the temperature readout highlights in warning tone.
const HOT_THRESHOLD_C: u32 = 85;
/// Polling cadence while the F9 overlay is open.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Packed readings: low 16 bits = GPU Celsius (0 = none), high 16 bits = CPU Celsius (0 = none).
static LATEST: AtomicU32 = AtomicU32::new(0);
/// Whether the F9 overlay is currently visible (controls active polling).
static VISIBLE: AtomicBool = AtomicBool::new(false);

struct Control {
    stop: bool,
    wake_seq: u64,
}

static CONTROL: Mutex<Control> = Mutex::new(Control {
    stop: false,
    wake_seq: 0,
});
static COND: Condvar = Condvar::new();
static THREAD: OnceLock<Mutex<Option<std::thread::JoinHandle<()>>>> = OnceLock::new();

fn pack(r: Readings) -> u32 {
    let g = r.gpu_c.unwrap_or(0).min(u16::MAX as u32);
    let c = r.cpu_c.unwrap_or(0).min(u16::MAX as u32);
    g | (c << 16)
}

fn unpack(bits: u32) -> Readings {
    let g = bits & 0xFFFF;
    let c = bits >> 16;
    Readings {
        gpu_c: (g != 0).then_some(g),
        cpu_c: (c != 0).then_some(c),
    }
}

/// Lock-free read of the latest GPU/CPU temperatures.
pub(crate) fn latest() -> Readings {
    unpack(LATEST.load(Ordering::Relaxed))
}

/// Updates whether the F9 overlay is visible and ensures the sampler thread is
/// running when shown.
pub(crate) fn set_visible(visible: bool) {
    VISIBLE.store(visible, Ordering::Release);
    if visible {
        ensure_started();
    }
    let mut ctrl = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
    ctrl.wake_seq = ctrl.wake_seq.wrapping_add(1);
    COND.notify_one();
}

/// Signals the background thermal sampler to exit and cleanly release DLL
/// handles (including `nvmlShutdown`, `D3DKMTCloseAdapter`, `PdhCloseQuery`).
pub fn shutdown() {
    VISIBLE.store(false, Ordering::Release);
    {
        let mut ctrl = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
        ctrl.stop = true;
        ctrl.wake_seq = ctrl.wake_seq.wrapping_add(1);
        COND.notify_all();
    }
    if let Some(slot) = THREAD.get() {
        let handle = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

fn ensure_started() {
    THREAD.get_or_init(|| {
        let handle = std::thread::Builder::new()
            .name("larp-temp-sampler".into())
            .spawn(sampler_loop)
            .ok();
        Mutex::new(handle)
    });
}

/// Validates a GPU temperature in whole degrees Celsius (`15..=115`).
pub(crate) fn sanitize_gpu_temp(celsius: i32) -> Option<u32> {
    (15..=115).contains(&celsius).then_some(celsius as u32)
}

/// Converts a Windows ACPI thermal zone reading (either tenths of Kelvin or
/// whole Kelvin) to whole degrees Celsius, rejecting bogus `0C`/`-273C` values
/// and static desktop BIOS stubs (such as the common `2900 dK` / `16.85C` stub).
pub(crate) fn sanitize_acpi_temp(raw: f64, deci_kelvin: bool) -> Option<u32> {
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    let kelvin = if deci_kelvin { raw / 10.0 } else { raw };
    let celsius = kelvin - 273.15;
    // Real desktop/laptop CPUs under load or idle on air/water sit in 20..=115C;
    // filtering < 20.0C cleanly suppresses the widespread 290.0 K (16.85C) and
    // 273.2 K (0.05C) static ACPI _TMP BIOS placeholders.
    if (20.0..=115.0).contains(&celsius) {
        Some(celsius.round() as u32)
    } else {
        None
    }
}

/// Formats temperatures as pure printable ASCII (`0x20..=0x7E`) guaranteed to
/// fit within the F9 overlay's 30-column grid alongside the `"Temp"` label.
/// Returns `(value_text, is_hot)`.
pub(crate) fn format_row(readings: Readings) -> Option<(String, bool)> {
    let text = match (readings.gpu_c, readings.cpu_c) {
        (Some(g), Some(c)) => format!("GPU {g}C  CPU {c}C"),
        (Some(g), None) => format!("GPU {g}C"),
        (None, Some(c)) => format!("CPU {c}C"),
        (None, None) => return None,
    };
    let hot = readings.gpu_c.is_some_and(|t| t >= HOT_THRESHOLD_C)
        || readings.cpu_c.is_some_and(|t| t >= HOT_THRESHOLD_C);
    Some((text, hot))
}

fn sampler_loop() {
    #[cfg(windows)]
    {
        let mut sensors = win::Sensors::open();
        loop {
            let should_stop = {
                let mut ctrl = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
                while !ctrl.stop && !VISIBLE.load(Ordering::Acquire) {
                    ctrl = COND.wait(ctrl).unwrap_or_else(|e| e.into_inner());
                }
                ctrl.stop
            };
            if should_stop {
                break;
            }
            let reading = sensors.sample();
            LATEST.store(pack(reading), Ordering::Relaxed);

            let ctrl = CONTROL.lock().unwrap_or_else(|e| e.into_inner());
            if ctrl.stop {
                break;
            }
            let seq = ctrl.wake_seq;
            let (ctrl, _) = COND
                .wait_timeout_while(ctrl, POLL_INTERVAL, |c| !c.stop && c.wake_seq == seq)
                .unwrap_or_else(|e| e.into_inner());
            if ctrl.stop {
                break;
            }
        }
        // `sensors` drops here, invoking nvmlShutdown / D3DKMTCloseAdapter / PdhCloseQuery.
        drop(sensors);
    }
}

#[cfg(windows)]
mod win {
    use super::{Readings, sanitize_acpi_temp, sanitize_gpu_temp};
    use std::ffi::{CStr, c_char, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    struct DllHandle(HMODULE);

    impl DllHandle {
        fn load(name: &str) -> Option<Self> {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: NUL-terminated UTF-16 module name.
            let h = unsafe { LoadLibraryW(wide.as_ptr()) };
            (!h.is_null()).then_some(Self(h))
        }

        fn load_path(path: &Path) -> Option<Self> {
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: NUL-terminated UTF-16 path.
            let h = unsafe { LoadLibraryW(wide.as_ptr()) };
            (!h.is_null()).then_some(Self(h))
        }

        unsafe fn proc(&self, symbol: &[u8]) -> Option<*const c_void> {
            debug_assert!(symbol.ends_with(&[0]));
            // SAFETY: valid loaded HMODULE and NUL-terminated ASCII symbol name.
            let p = unsafe { GetProcAddress(self.0, symbol.as_ptr()) }?;
            Some(p as *const c_void)
        }
    }

    impl Drop for DllHandle {
        fn drop(&mut self) {
            // SAFETY: paired with `LoadLibraryW`.
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }

    // -----------------------------------------------------------------------
    // 1. NVIDIA NVML (`nvml.dll`)
    // -----------------------------------------------------------------------

    type NvmlDevice = *mut c_void;
    type NvmlInitV2 = unsafe extern "C" fn() -> i32;
    type NvmlShutdown = unsafe extern "C" fn() -> i32;
    type NvmlDeviceGetCountV2 = unsafe extern "C" fn(*mut u32) -> i32;
    type NvmlDeviceGetHandleByIndexV2 = unsafe extern "C" fn(u32, *mut NvmlDevice) -> i32;
    type NvmlDeviceGetName = unsafe extern "C" fn(NvmlDevice, *mut c_char, u32) -> i32;
    type NvmlDeviceGetTemperature = unsafe extern "C" fn(NvmlDevice, u32, *mut u32) -> i32;

    struct NvmlBackend {
        _dll: DllHandle,
        shutdown: NvmlShutdown,
        get_temp: NvmlDeviceGetTemperature,
        device: NvmlDevice,
    }

    impl NvmlBackend {
        fn open(adapter_name: Option<&str>) -> Option<Self> {
            let dll = DllHandle::load("nvml.dll").or_else(|| {
                let pf = std::env::var_os("ProgramFiles")?;
                let path = Path::new(&pf)
                    .join("NVIDIA Corporation")
                    .join("NVSMI")
                    .join("nvml.dll");
                DllHandle::load_path(&path)
            })?;

            // SAFETY: resolving documented NVML C API symbols from loaded `nvml.dll`.
            unsafe {
                let init: NvmlInitV2 = std::mem::transmute(dll.proc(b"nvmlInit_v2\0")?);
                let shutdown: NvmlShutdown = std::mem::transmute(dll.proc(b"nvmlShutdown\0")?);
                let get_handle: NvmlDeviceGetHandleByIndexV2 =
                    std::mem::transmute(dll.proc(b"nvmlDeviceGetHandleByIndex_v2\0")?);
                let get_temp: NvmlDeviceGetTemperature =
                    std::mem::transmute(dll.proc(b"nvmlDeviceGetTemperature\0")?);
                let get_count: Option<NvmlDeviceGetCountV2> =
                    dll.proc(b"nvmlDeviceGetCount_v2\0").map(|p| std::mem::transmute(p));
                let get_name: Option<NvmlDeviceGetName> =
                    dll.proc(b"nvmlDeviceGetName\0").map(|p| std::mem::transmute(p));

                if init() != 0 {
                    return None;
                }

                let mut chosen: NvmlDevice = std::ptr::null_mut();
                if let (Some(want), Some(get_count), Some(get_name)) =
                    (adapter_name, get_count, get_name)
                {
                    let want_lower = want.to_ascii_lowercase();
                    let mut count = 0u32;
                    if get_count(&mut count) == 0 {
                        for idx in 0..count.min(16) {
                            let mut dev: NvmlDevice = std::ptr::null_mut();
                            if get_handle(idx, &mut dev) == 0 && !dev.is_null() {
                                let mut buf = [0u8; 96];
                                if get_name(dev, buf.as_mut_ptr().cast(), buf.len() as u32) == 0 {
                                    buf[95] = 0;
                                    if let Ok(cstr) = CStr::from_bytes_until_nul(&buf) {
                                        let name = cstr.to_string_lossy().to_ascii_lowercase();
                                        if !name.is_empty()
                                            && (want_lower.contains(&name) || name.contains(&want_lower))
                                        {
                                            chosen = dev;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if chosen.is_null() && get_handle(0, &mut chosen) != 0 {
                    let _ = shutdown();
                    return None;
                }
                if chosen.is_null() {
                    let _ = shutdown();
                    return None;
                }

                let backend = Self {
                    _dll: dll,
                    shutdown,
                    get_temp,
                    device: chosen,
                };
                if backend.sample().is_some() {
                    Some(backend)
                } else {
                    None
                }
            }
        }

        fn sample(&self) -> Option<u32> {
            const NVML_TEMPERATURE_GPU: u32 = 0;
            let mut temp = 0u32;
            // SAFETY: valid initialized NVML handle and out pointer.
            let rc = unsafe { (self.get_temp)(self.device, NVML_TEMPERATURE_GPU, &mut temp) };
            (rc == 0)
                .then(|| sanitize_gpu_temp(temp as i32))
                .flatten()
        }
    }

    impl Drop for NvmlBackend {
        fn drop(&mut self) {
            // SAFETY: paired with successful `nvmlInit_v2`; runs before `_dll` drops.
            unsafe {
                let _ = (self.shutdown)();
            }
        }
    }

    // -----------------------------------------------------------------------
    // 2. Windows WDDM D3DKMT (`gdi32.dll`) — NVIDIA, AMD, Intel universal
    // -----------------------------------------------------------------------

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    struct D3dkmtOpenAdapterFromLuid {
        adapter_luid: Luid,
        h_adapter: u32,
    }

    #[repr(C)]
    struct D3dkmtCloseAdapter {
        h_adapter: u32,
    }

    #[repr(C)]
    struct D3dkmtQueryAdapterInfo {
        h_adapter: u32,
        query_type: u32,
        private_driver_data: *mut c_void,
        private_driver_data_size: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct D3dkmtAdapterPerfData {
        physical_adapter_index: u32,
        memory_frequency: u64,
        max_memory_frequency: u64,
        max_memory_frequency_oc: u64,
        memory_bandwidth: u64,
        pcie_bandwidth: u64,
        fan_rpm: u32,
        power: u32,
        temperature: u32, // tenths of a degree Celsius
        power_state_override: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct D3dkmtAdapterInfo {
        h_adapter: u32,
        adapter_luid: Luid,
        num_of_sources: u32,
        present_move_regions_preferred: i32,
    }

    #[repr(C)]
    struct D3dkmtEnumAdapters2 {
        num_adapters: u32,
        adapters: *mut D3dkmtAdapterInfo,
    }

    type FnOpenFromLuid = unsafe extern "system" fn(*mut D3dkmtOpenAdapterFromLuid) -> i32;
    type FnEnumAdapters2 = unsafe extern "system" fn(*mut D3dkmtEnumAdapters2) -> i32;
    type FnQueryAdapterInfo = unsafe extern "system" fn(*const D3dkmtQueryAdapterInfo) -> i32;
    type FnCloseAdapter = unsafe extern "system" fn(*const D3dkmtCloseAdapter) -> i32;

    const KMTQAITYPE_ADAPTERPERFDATA: u32 = 62;

    struct D3dkmtBackend {
        _dll: DllHandle,
        query: FnQueryAdapterInfo,
        close: FnCloseAdapter,
        h_adapter: u32,
    }

    impl D3dkmtBackend {
        fn query_temp(query: FnQueryAdapterInfo, h_adapter: u32) -> Option<u32> {
            let mut perf = D3dkmtAdapterPerfData::default();
            let req = D3dkmtQueryAdapterInfo {
                h_adapter,
                query_type: KMTQAITYPE_ADAPTERPERFDATA,
                private_driver_data: (&raw mut perf).cast(),
                private_driver_data_size: std::mem::size_of::<D3dkmtAdapterPerfData>() as u32,
            };
            // SAFETY: valid D3DKMT adapter handle and properly sized perf-data struct.
            let st = unsafe { query(&req) };
            if st != 0 || perf.temperature == 0 {
                return None;
            }
            let celsius = i32::try_from(perf.temperature.saturating_add(5) / 10).unwrap_or(i32::MAX);
            sanitize_gpu_temp(celsius)
        }

        fn open(luid: Option<(u32, i32)>) -> Option<Self> {
            let dll = DllHandle::load("gdi32.dll")?;
            // SAFETY: resolving documented WDDM D3DKMT entry points from `gdi32.dll`.
            unsafe {
                let open_luid: FnOpenFromLuid =
                    std::mem::transmute(dll.proc(b"D3DKMTOpenAdapterFromLuid\0")?);
                let query: FnQueryAdapterInfo =
                    std::mem::transmute(dll.proc(b"D3DKMTQueryAdapterInfo\0")?);
                let close: FnCloseAdapter =
                    std::mem::transmute(dll.proc(b"D3DKMTCloseAdapter\0")?);

                // First try the exact active DXGI adapter LUID if available.
                if let Some((low_part, high_part)) = luid {
                    let mut open_req = D3dkmtOpenAdapterFromLuid {
                        adapter_luid: Luid {
                            low_part,
                            high_part,
                        },
                        h_adapter: 0,
                    };
                    if open_luid(&mut open_req) == 0 && open_req.h_adapter != 0 {
                        if Self::query_temp(query, open_req.h_adapter).is_some() {
                            return Some(Self {
                                _dll: dll,
                                query,
                                close,
                                h_adapter: open_req.h_adapter,
                            });
                        }
                        let _ = close(&D3dkmtCloseAdapter {
                            h_adapter: open_req.h_adapter,
                        });
                    }
                }

                // Fallback: enumerate adapters and pick the first reporting a valid GPU temperature.
                if let Some(enum_ptr) = dll.proc(b"D3DKMTEnumAdapters2\0") {
                    let enum_adapters: FnEnumAdapters2 = std::mem::transmute(enum_ptr);
                    let mut req = D3dkmtEnumAdapters2 {
                        num_adapters: 0,
                        adapters: std::ptr::null_mut(),
                    };
                    if enum_adapters(&mut req) == 0 && req.num_adapters > 0 {
                        let mut list =
                            vec![D3dkmtAdapterInfo::default(); req.num_adapters as usize];
                        req.adapters = list.as_mut_ptr();
                        if enum_adapters(&mut req) == 0 {
                            let mut kept: Option<u32> = None;
                            for entry in list.iter().take(req.num_adapters as usize) {
                                if kept.is_none()
                                    && entry.h_adapter != 0
                                    && Self::query_temp(query, entry.h_adapter).is_some()
                                {
                                    kept = Some(entry.h_adapter);
                                } else if entry.h_adapter != 0 {
                                    let _ = close(&D3dkmtCloseAdapter {
                                        h_adapter: entry.h_adapter,
                                    });
                                }
                            }
                            if let Some(h_adapter) = kept {
                                return Some(Self {
                                    _dll: dll,
                                    query,
                                    close,
                                    h_adapter,
                                });
                            }
                        }
                    }
                }

                None
            }
        }

        fn sample(&self) -> Option<u32> {
            Self::query_temp(self.query, self.h_adapter)
        }
    }

    impl Drop for D3dkmtBackend {
        fn drop(&mut self) {
            // SAFETY: paired with successful open/enum; runs before `_dll` drops.
            unsafe {
                let _ = (self.close)(&D3dkmtCloseAdapter {
                    h_adapter: self.h_adapter,
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // 3. AMD ADL2 (`atiadlxx.dll`) — fallback for older AMD drivers
    // -----------------------------------------------------------------------

    #[repr(C)]
    struct AdlTemperature {
        size: i32,
        temperature: i32, // millidegrees Celsius
    }

    type AdlMallocCb = unsafe extern "C" fn(i32) -> *mut c_void;
    type Adl2Create = unsafe extern "C" fn(AdlMallocCb, i32, *mut *mut c_void) -> i32;
    type Adl2Destroy = unsafe extern "C" fn(*mut c_void) -> i32;
    type Adl2NumAdapters = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
    type Adl2OdnTempGet = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;
    type Adl2Od5TempGet = unsafe extern "C" fn(*mut c_void, i32, i32, *mut AdlTemperature) -> i32;

    unsafe extern "C" fn adl_malloc(size: i32) -> *mut c_void {
        use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc};
        if size <= 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: standard process heap allocation for ADL callback.
        unsafe { HeapAlloc(GetProcessHeap(), 0, size as usize) }
    }

    struct AdlBackend {
        _dll: DllHandle,
        ctx: *mut c_void,
        destroy: Adl2Destroy,
        odn_temp: Option<Adl2OdnTempGet>,
        od5_temp: Option<Adl2Od5TempGet>,
        adapter_index: i32,
    }

    impl AdlBackend {
        unsafe fn query_adapter(
            ctx: *mut c_void,
            odn_temp: Option<Adl2OdnTempGet>,
            od5_temp: Option<Adl2Od5TempGet>,
            adapter_index: i32,
        ) -> Option<u32> {
            // SAFETY: valid ADL2 context and adapter index.
            unsafe {
                if let Some(odn) = odn_temp {
                    let mut milli = 0i32;
                    // 1 = EDGE temperature
                    if odn(ctx, adapter_index, 1, &mut milli) == 0
                        && let Some(c) = sanitize_gpu_temp(milli.saturating_add(500) / 1000)
                    {
                        return Some(c);
                    }
                }
                if let Some(od5) = od5_temp {
                    let mut t = AdlTemperature {
                        size: std::mem::size_of::<AdlTemperature>() as i32,
                        temperature: 0,
                    };
                    if od5(ctx, adapter_index, 0, &mut t) == 0
                        && let Some(c) = sanitize_gpu_temp(t.temperature.saturating_add(500) / 1000)
                    {
                        return Some(c);
                    }
                }
            }
            None
        }

        fn open() -> Option<Self> {
            let dll = DllHandle::load("atiadlxx.dll")?;
            // SAFETY: resolving documented ADL2 C symbols from `atiadlxx.dll`.
            unsafe {
                let create: Adl2Create =
                    std::mem::transmute(dll.proc(b"ADL2_Main_Control_Create\0")?);
                let destroy: Adl2Destroy =
                    std::mem::transmute(dll.proc(b"ADL2_Main_Control_Destroy\0")?);
                let num_adapters: Adl2NumAdapters =
                    std::mem::transmute(dll.proc(b"ADL2_Adapter_NumberOfAdapters_Get\0")?);
                let odn_temp: Option<Adl2OdnTempGet> = dll
                    .proc(b"ADL2_OverdriveN_Temperature_Get\0")
                    .map(|p| std::mem::transmute(p));
                let od5_temp: Option<Adl2Od5TempGet> = dll
                    .proc(b"ADL2_Overdrive5_Temperature_Get\0")
                    .map(|p| std::mem::transmute(p));
                if odn_temp.is_none() && od5_temp.is_none() {
                    return None;
                }
                let mut ctx: *mut c_void = std::ptr::null_mut();
                if create(adl_malloc, 1, &mut ctx) != 0 || ctx.is_null() {
                    return None;
                }
                let mut count = 0i32;
                if num_adapters(ctx, &mut count) != 0 || count <= 0 {
                    let _ = destroy(ctx);
                    return None;
                }
                for idx in 0..count.min(16) {
                    if Self::query_adapter(ctx, odn_temp, od5_temp, idx).is_some() {
                        return Some(Self {
                            _dll: dll,
                            ctx,
                            destroy,
                            odn_temp,
                            od5_temp,
                            adapter_index: idx,
                        });
                    }
                }
                let _ = destroy(ctx);
                None
            }
        }

        fn sample(&self) -> Option<u32> {
            // SAFETY: valid ADL2 context and adapter index.
            unsafe { Self::query_adapter(self.ctx, self.odn_temp, self.od5_temp, self.adapter_index) }
        }
    }

    impl Drop for AdlBackend {
        fn drop(&mut self) {
            // SAFETY: paired with `ADL2_Main_Control_Create`; runs before `_dll` drops.
            unsafe {
                let _ = (self.destroy)(self.ctx);
            }
        }
    }

    enum GpuBackend {
        Nvml(NvmlBackend),
        D3dkmt(D3dkmtBackend),
        Adl(AdlBackend),
    }

    impl GpuBackend {
        fn open() -> Option<Self> {
            let identity = crate::host::host().and_then(|h| h.adapter_identity());
            let vendor_id = identity.as_ref().map(|i| i.vendor_id);
            let adapter_name = identity.as_ref().map(|i| i.description.as_str());
            let luid = identity.as_ref().map(|i| (i.luid_low, i.luid_high));

            // Prefer NVML on NVIDIA GPUs (or when host adapter is not yet created).
            if (vendor_id.is_none() || vendor_id == Some(0x10DE))
                && let Some(nvml) = NvmlBackend::open(adapter_name)
            {
                tracing::debug!("perf overlay temps: GPU sensor using NVML");
                return Some(Self::Nvml(nvml));
            }
            // Universal WDDM 2.4+ D3DKMT (NVIDIA, AMD, Intel, matched by LUID).
            if let Some(d3dkmt) = D3dkmtBackend::open(luid) {
                tracing::debug!("perf overlay temps: GPU sensor using WDDM D3DKMT");
                return Some(Self::D3dkmt(d3dkmt));
            }
            // Fallback for older AMD drivers without WDDM thermal reporting.
            if (vendor_id.is_none() || vendor_id == Some(0x1002))
                && let Some(adl) = AdlBackend::open()
            {
                tracing::debug!("perf overlay temps: GPU sensor using AMD ADL2");
                return Some(Self::Adl(adl));
            }
            None
        }

        fn sample(&self) -> Option<u32> {
            match self {
                Self::Nvml(b) => b.sample(),
                Self::D3dkmt(b) => b.sample(),
                Self::Adl(b) => b.sample(),
            }
        }
    }

    // -----------------------------------------------------------------------
    // 4. Windows PDH ACPI Thermal Zones (`pdh.dll`, locale-independent English)
    // -----------------------------------------------------------------------

    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const PDH_CSTATUS_VALID_DATA: u32 = 0;
    const PDH_CSTATUS_NEW_DATA: u32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtCounterValue {
        c_status: u32,
        _pad: u32,
        double_value: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtCounterValueItemW {
        name: *mut u16,
        fmt_value: PdhFmtCounterValue,
    }

    type FnPdhOpenQueryW = unsafe extern "system" fn(*const u16, usize, *mut *mut c_void) -> u32;
    type FnPdhAddEnglishCounterW =
        unsafe extern "system" fn(*mut c_void, *const u16, usize, *mut *mut c_void) -> u32;
    type FnPdhCollectQueryData = unsafe extern "system" fn(*mut c_void) -> u32;
    type FnPdhGetFormattedCounterArrayW = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *mut u32,
        *mut u32,
        *mut PdhFmtCounterValueItemW,
    ) -> u32;
    type FnPdhCloseQuery = unsafe extern "system" fn(*mut c_void) -> u32;

    const _: () = assert!(
        std::mem::align_of::<PdhFmtCounterValueItemW>() <= std::mem::align_of::<u64>()
    );

    struct PdhThermalBackend {
        _dll: DllHandle,
        query: *mut c_void,
        counter: *mut c_void,
        collect: FnPdhCollectQueryData,
        get_array: FnPdhGetFormattedCounterArrayW,
        close: FnPdhCloseQuery,
        deci_kelvin: bool,
        /// 8-byte aligned backing store for `PdhFmtCounterValueItemW` arrays.
        buf: Vec<u64>,
    }

    impl PdhThermalBackend {
        unsafe fn sample_query(
            query: *mut c_void,
            counter: *mut c_void,
            collect: FnPdhCollectQueryData,
            get_array: FnPdhGetFormattedCounterArrayW,
            deci_kelvin: bool,
            buf: &mut Vec<u64>,
        ) -> Option<u32> {
            // SAFETY: valid open PDH query and counter handles.
            unsafe {
                if collect(query) != 0 {
                    return None;
                }
                let mut buf_size = 0u32;
                let mut item_count = 0u32;
                let st = get_array(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    std::ptr::null_mut(),
                );
                if st != PDH_MORE_DATA || buf_size == 0 || item_count == 0 {
                    return None;
                }
                let words = (buf_size as usize).div_ceil(std::mem::size_of::<u64>());
                if buf.len() < words {
                    buf.resize(words, 0);
                }
                let byte_cap = buf.len() * std::mem::size_of::<u64>();
                buf_size = u32::try_from(byte_cap).unwrap_or(u32::MAX);
                let st = get_array(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    buf.as_mut_ptr().cast(),
                );
                if st != 0 {
                    return None;
                }
                let max_items = byte_cap / std::mem::size_of::<PdhFmtCounterValueItemW>();
                let count = (item_count as usize).min(max_items);
                // SAFETY: `buf` is 8-byte aligned (`>= align_of::<PdhFmtCounterValueItemW>`)
                // and `count * size_of::<PdhFmtCounterValueItemW>() <= byte_cap`.
                let items = std::slice::from_raw_parts(
                    buf.as_ptr().cast::<PdhFmtCounterValueItemW>(),
                    count,
                );
                items
                    .iter()
                    .filter(|it| {
                        matches!(
                            it.fmt_value.c_status,
                            PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                        )
                    })
                    .filter_map(|it| sanitize_acpi_temp(it.fmt_value.double_value, deci_kelvin))
                    .max()
            }
        }

        fn open() -> Option<Self> {
            let dll = DllHandle::load("pdh.dll")?;
            // SAFETY: resolving documented `pdh.dll` functions.
            unsafe {
                let open_query: FnPdhOpenQueryW =
                    std::mem::transmute(dll.proc(b"PdhOpenQueryW\0")?);
                let add_counter: FnPdhAddEnglishCounterW =
                    std::mem::transmute(dll.proc(b"PdhAddEnglishCounterW\0")?);
                let collect: FnPdhCollectQueryData =
                    std::mem::transmute(dll.proc(b"PdhCollectQueryData\0")?);
                let get_array: FnPdhGetFormattedCounterArrayW =
                    std::mem::transmute(dll.proc(b"PdhGetFormattedCounterArrayW\0")?);
                let close: FnPdhCloseQuery =
                    std::mem::transmute(dll.proc(b"PdhCloseQuery\0")?);

                for (path, deci_kelvin) in [
                    (r"\Thermal Zone Information(*)\High Precision Temperature", true),
                    (r"\Thermal Zone Information(*)\Temperature", false),
                ] {
                    let mut query: *mut c_void = std::ptr::null_mut();
                    if open_query(std::ptr::null(), 0, &mut query) != 0 || query.is_null() {
                        continue;
                    }
                    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                    let mut counter: *mut c_void = std::ptr::null_mut();
                    if add_counter(query, wide.as_ptr(), 0, &mut counter) != 0
                        || counter.is_null()
                    {
                        let _ = close(query);
                        continue;
                    }
                    let mut buf = Vec::new();
                    if Self::sample_query(query, counter, collect, get_array, deci_kelvin, &mut buf)
                        .is_some()
                    {
                        tracing::debug!(
                            deci_kelvin,
                            "perf overlay temps: CPU sensor using PDH Thermal Zone Information"
                        );
                        return Some(Self {
                            _dll: dll,
                            query,
                            counter,
                            collect,
                            get_array,
                            close,
                            deci_kelvin,
                            buf,
                        });
                    }
                    let _ = close(query);
                }

                None
            }
        }

        fn sample(&mut self) -> Option<u32> {
            // SAFETY: valid open PDH query and counter handles.
            unsafe {
                Self::sample_query(
                    self.query,
                    self.counter,
                    self.collect,
                    self.get_array,
                    self.deci_kelvin,
                    &mut self.buf,
                )
            }
        }
    }

    impl Drop for PdhThermalBackend {
        fn drop(&mut self) {
            // SAFETY: paired with `PdhOpenQueryW`; runs before `_dll` drops.
            unsafe {
                let _ = (self.close)(self.query);
            }
        }
    }

    pub(super) struct Sensors {
        gpu: Option<GpuBackend>,
        cpu: Option<PdhThermalBackend>,
    }

    impl Sensors {
        pub(super) fn open() -> Self {
            Self {
                gpu: GpuBackend::open(),
                cpu: PdhThermalBackend::open(),
            }
        }

        pub(super) fn sample(&mut self) -> Readings {
            Readings {
                gpu_c: self.gpu.as_ref().and_then(GpuBackend::sample),
                cpu_c: self.cpu.as_mut().and_then(PdhThermalBackend::sample),
            }
        }
    }

    #[cfg(test)]
    pub(super) fn probe_once() -> Readings {
        let mut s = Sensors::open();
        s.sample()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_and_acpi_temp_sanitization_rejects_bogus_and_stub_readings() {
        for bad in [-273, -1, 0, 10, 14, 116, 255, 999] {
            assert_eq!(sanitize_gpu_temp(bad), None, "gpu {bad}");
        }
        for good in [15u32, 37, 64, 85, 115] {
            assert_eq!(sanitize_gpu_temp(good as i32), Some(good), "gpu {good}");
        }

        // ACPI deci-Kelvin: 0 K (-273C), 2732 (0.05C), 2900 (16.85C AM4 stub), >115C, NaN, inf.
        for bad in [f64::NAN, f64::INFINITY, -10.0, 0.0, 2732.0, 2900.0, 2930.0, 3900.0] {
            assert_eq!(sanitize_acpi_temp(bad, true), None, "deci-K {bad}");
        }
        // Plausible Celsius readings: 25C (2981.5 dK), 58C (3311.5 dK), 95C (3681.5 dK).
        assert_eq!(sanitize_acpi_temp(2982.0, true), Some(25));
        assert_eq!(sanitize_acpi_temp(3312.0, true), Some(58));
        assert_eq!(sanitize_acpi_temp(3682.0, true), Some(95));
        // Whole Kelvin mode: 290 K stub rejected, 331 K (~58C) accepted.
        assert_eq!(sanitize_acpi_temp(290.0, false), None);
        assert_eq!(sanitize_acpi_temp(331.0, false), Some(58));
    }

    #[test]
    fn formatted_temperature_rows_are_printable_ascii_and_fit_f9_width() {
        let cases = [
            (Readings { gpu_c: None, cpu_c: None }, None),
            (Readings { gpu_c: Some(64), cpu_c: None }, Some(("GPU 64C", false))),
            (Readings { gpu_c: None, cpu_c: Some(58) }, Some(("CPU 58C", false))),
            (Readings { gpu_c: Some(64), cpu_c: Some(58) }, Some(("GPU 64C  CPU 58C", false))),
            (Readings { gpu_c: Some(88), cpu_c: Some(72) }, Some(("GPU 88C  CPU 72C", true))),
            (Readings { gpu_c: Some(70), cpu_c: Some(92) }, Some(("GPU 70C  CPU 92C", true))),
            (Readings { gpu_c: Some(105), cpu_c: Some(102) }, Some(("GPU 105C  CPU 102C", true))),
        ];
        for (readings, expected) in cases {
            let got = format_row(readings);
            match (got, expected) {
                (None, None) => {}
                (Some((text, hot)), Some((exp_text, exp_hot))) => {
                    assert_eq!(text, exp_text);
                    assert_eq!(hot, exp_hot);
                    // Printable ASCII only (font.rs 0x20..=0x7E) — no Unicode degree symbol.
                    assert!(text.bytes().all(|b| (0x20..=0x7E).contains(&b)), "{text}");
                    // Must fit beside the "Temp" label inside the 30-column F9 panel.
                    assert!("Temp".len() + 1 + text.len() <= 30, "{text}");
                }
                other => panic!("mismatch for {readings:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn pack_and_unpack_roundtrip() {
        for r in [
            Readings { gpu_c: None, cpu_c: None },
            Readings { gpu_c: Some(42), cpu_c: None },
            Readings { gpu_c: None, cpu_c: Some(67) },
            Readings { gpu_c: Some(74), cpu_c: Some(68) },
        ] {
            assert_eq!(unpack(pack(r)), r);
        }
    }

    #[cfg(windows)]
    #[test]
    fn live_windows_thermal_probe_is_safe_and_plausible() {
        let r = win::probe_once();
        eprintln!("live thermal probe: gpu={:?}C cpu={:?}C", r.gpu_c, r.cpu_c);
        if let Some(g) = r.gpu_c {
            assert!((15..=115).contains(&g), "unexpected GPU temp {g}C");
        }
        if let Some(c) = r.cpu_c {
            assert!((20..=115).contains(&c), "unexpected CPU temp {c}C");
        }
    }
}
