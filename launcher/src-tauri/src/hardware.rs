use serde::Serialize;

#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_DESC1, IDXGIAdapter1};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    pub vendor_id: Option<u32>,
    vram_bytes: Option<usize>,
    logical_cores: usize,
    os: String,
    /// The primary display, where the game opens (None when it cannot be read
    /// or was not asked for: [`Hardware::with_display`]).
    display: Option<DisplayInfo>,
}

/// What the launcher shows of the primary display.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    /// Highest progressive refresh rate at the current resolution, never below `refresh_hz`.
    pub max_refresh_hz: u32,
}

/// An active monitor returned by `list_monitors` for monitor selection (`LARP_MONITOR`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub device_name: String,
    pub friendly_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub is_primary: bool,
}

/// A DXGI adapter as far as telling GPUs apart goes. The LUID is left out on
/// purpose: it is all that differs when a virtual display lists a card again.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adapter {
    pub vendor: u32,
    pub device: u32,
    pub subsys: u32,
    pub revision: u32,
    pub vram: u64,
    pub software: bool,
}

#[cfg(any(windows, test))]
impl Adapter {
    /// Not software (Basic Render Driver) and not a virtual display adapter
    /// without video memory (Parsec, remote desktop): no choice for a game.
    pub fn is_real_gpu(&self) -> bool {
        !self.software && (self.vram > 0 || matches!(self.vendor, 0x10de | 0x1002 | 0x8086))
    }
}

#[cfg(windows)]
impl From<&DXGI_ADAPTER_DESC1> for Adapter {
    fn from(desc: &DXGI_ADAPTER_DESC1) -> Self {
        use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE;
        Self {
            vendor: desc.VendorId,
            device: desc.DeviceId,
            subsys: desc.SubSysId,
            revision: desc.Revision,
            vram: desc.DedicatedVideoMemory as u64,
            software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
        }
    }
}

/// Indices of the physical GPUs in `all`, first entry wins: a card listed
/// again under another LUID (a virtual display driver) counts once. Two
/// identical cards count once too, which is fine for choosing a GPU: they are
/// equally fast.
#[cfg(any(windows, test))]
pub fn physical_gpus(all: &[Adapter]) -> Vec<usize> {
    let (mut seen, mut keep) = (Vec::new(), Vec::new());
    for (index, adapter) in all.iter().enumerate() {
        if adapter.is_real_gpu() && !seen.contains(adapter) {
            seen.push(*adapter);
            keep.push(index);
        }
    }
    keep
}

/// Every DXGI adapter with its descriptor, in high-performance order when
/// Windows can sort them (IDXGIFactory6), otherwise in DXGI's own order.
#[cfg(windows)]
pub(crate) fn dxgi_adapters() -> Vec<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> {
    use windows::{
        Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIFactory1, IDXGIFactory6,
        },
        core::Interface,
    };

    // SAFETY: plain DXGI queries; DXGI fills the descriptors.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return Vec::new();
        };
        let preferred = factory.cast::<IDXGIFactory6>().ok();
        (0..)
            .map_while(|index| match &preferred {
                Some(sorted) => sorted
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                    .ok(),
                None => factory.EnumAdapters1(index).ok(),
            })
            .filter_map(|adapter| adapter.GetDesc1().ok().map(|desc| (adapter, desc)))
            .collect()
    }
}

#[cfg(windows)]
pub fn detect() -> Hardware {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };

    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let all = dxgi_adapters();
    let cards: Vec<Adapter> = all.iter().map(|(_, desc)| Adapter::from(desc)).collect();
    // The entries of a card listed twice describe the same card.
    let adapter = physical_gpus(&cards).first().map(|&index| all[index].1);
    // ntdll fills the sized version structure.
    let os = if unsafe { RtlGetVersion(&mut version) }.is_ok() {
        let name = if version.dwBuildNumber >= 22000 {
            "Windows 11"
        } else {
            "Windows"
        };
        format!(
            "{name} · {}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    } else {
        "Windows".into()
    };
    Hardware {
        gpu: adapter.as_ref().map(|desc| {
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned()
        }),
        vendor_id: adapter.as_ref().map(|desc| desc.VendorId),
        vram_bytes: adapter.map(|desc| desc.DedicatedVideoMemory),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os,
        display: None,
    }
}

#[cfg(not(windows))]
pub fn detect() -> Hardware {
    Hardware {
        gpu: None,
        vendor_id: None,
        vram_bytes: None,
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: std::env::consts::OS.to_owned(),
        display: None,
    }
}

impl Hardware {
    /// With the primary display read as well (`detect` leaves it out: the Play
    /// checks in `process.rs` only need the GPU).
    pub fn with_display(mut self) -> Self {
        self.display = primary_display().map(|monitor| monitor.info());
        self
    }
}

// ---------------------------------------------------------------------------
// Primary display
// ---------------------------------------------------------------------------

/// A display mode as Windows lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub interlaced: bool,
}

/// A display: its name, its current mode and the modes it offers.
#[derive(Clone, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Monitor {
    pub name: String,
    pub current: Mode,
    pub modes: Vec<Mode>,
}

impl Monitor {
    pub fn info(&self) -> DisplayInfo {
        DisplayInfo {
            name: self.name.clone(),
            width: self.current.width,
            height: self.current.height,
            refresh_hz: self.current.hz,
            max_refresh_hz: rates_at_size(self.current, &self.modes).fold(self.current.hz, u32::max),
        }
    }
}

/// Progressive refresh rates offered at the size of `current`.
fn rates_at_size(current: Mode, modes: &[Mode]) -> impl Iterator<Item = u32> + '_ {
    modes
        .iter()
        .filter(move |mode| !mode.interlaced && (mode.width, mode.height) == (current.width, current.height))
        .map(|mode| mode.hz)
}

/// The fastest progressive rate at the current size when it is clearly
/// faster: at least 10 Hz and 15 % more, so 59/60, 119/120 and 144/165 stay quiet.
pub fn faster_refresh(current: Mode, modes: &[Mode]) -> Option<u32> {
    let best = rates_at_size(current, modes).max()?;
    (best >= current.hz.saturating_add(10) && u64::from(best) * 100 >= u64::from(current.hz) * 115)
        .then_some(best)
}

/// The primary display, where the game window opens, with the progressive
/// modes Windows offers for it. None in a remote session, whose modes are
/// made up, and when Windows reports no real refresh rate (0 and 1 stand for
/// the hardware default).
#[cfg(windows)]
pub fn primary_display() -> Option<Monitor> {
    use windows::{
        Win32::{
            Graphics::Gdi::{
                DEVMODEW, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, DM_INTERLACED, ENUM_CURRENT_SETTINGS,
                ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW, EnumDisplaySettingsW,
            },
            UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION},
        },
        core::PCWSTR,
    };

    // SAFETY: reads one system metric.
    if unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0 {
        return None;
    }
    let device = (0..)
        .map_while(|index| {
            let mut device = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: `device` is a sized DISPLAY_DEVICEW for Windows to fill.
            unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0) }
                .as_bool()
                .then_some(device)
        })
        .find(|device| device.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE))?;
    let gdi = PCWSTR(device.DeviceName.as_ptr());
    let read = |index: ENUM_DISPLAY_SETTINGS_MODE| {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: `gdi` is the device's NUL-terminated name and `dm` a sized DEVMODEW.
        unsafe { EnumDisplaySettingsW(gdi, index, &mut dm) }.as_bool().then(|| Mode {
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            hz: dm.dmDisplayFrequency,
            // SAFETY: displays fill dmDisplayFlags (dmNup is the printer meaning).
            interlaced: unsafe { dm.Anonymous2.dmDisplayFlags } & DM_INTERLACED.0 != 0,
        })
    };
    let current = read(ENUM_CURRENT_SETTINGS).filter(|mode| mode.hz > 1)?;
    let mut modes: Vec<Mode> = Vec::new();
    // Not EDS_RAWMODE, which adds modes the monitor cannot show. The bound only
    // guards against a driver that never ends the list.
    for mode in (0..10_000).map_while(|index| read(ENUM_DISPLAY_SETTINGS_MODE(index))) {
        if !mode.interlaced && !modes.contains(&mode) {
            modes.push(mode);
        }
    }
    let gdi_name = utf16_until_nul(&device.DeviceName);
    let name = monitor_name(&gdi_name).unwrap_or_else(|| gdi_name.trim_start_matches(r"\\.\").to_owned());
    Some(Monitor { name, current, modes })
}

#[cfg(not(windows))]
pub fn primary_display() -> Option<Monitor> {
    None
}

/// Sorts active monitors with the primary display first, then by device name,
/// deduplicating case-insensitive device names while keeping the first entry.
fn normalize_monitors(monitors: &mut Vec<MonitorInfo>) {
    let mut seen: Vec<String> = Vec::new();
    monitors.retain(|m| {
        let key = m.device_name.to_ascii_lowercase();
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
}

/// All currently active non-mirroring displays on this PC, primary first.
#[cfg(windows)]
pub fn list_monitors() -> Vec<MonitorInfo> {
    use windows::{
        Win32::Graphics::Gdi::{
            DEVMODEW, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_MIRRORING_DRIVER,
            DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, ENUM_CURRENT_SETTINGS,
            EnumDisplayDevicesW, EnumDisplaySettingsW,
        },
        core::PCWSTR,
    };

    let friendly_map = display_config_friendly_names();
    let mut monitors = Vec::new();
    for index in 0u32.. {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `device` is a sized DISPLAY_DEVICEW for Windows to fill.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0) }.as_bool() {
            break;
        }
        if !device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE)
            || device.StateFlags.contains(DISPLAY_DEVICE_MIRRORING_DRIVER)
        {
            continue;
        }
        let gdi = PCWSTR(device.DeviceName.as_ptr());
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: `gdi` is NUL-terminated and `dm` is a sized DEVMODEW.
        if !unsafe { EnumDisplaySettingsW(gdi, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool() {
            continue;
        }
        if dm.dmPelsWidth == 0 || dm.dmPelsHeight == 0 {
            continue;
        }
        let device_name = utf16_until_nul(&device.DeviceName);
        if device_name.is_empty() {
            continue;
        }
        let friendly_name = friendly_map
            .iter()
            .find(|(gdi_name, _)| gdi_name.eq_ignore_ascii_case(&device_name))
            .map(|(_, friendly)| friendly.clone())
            .unwrap_or_else(|| {
                let device_str = utf16_until_nul(&device.DeviceString);
                let short = device_name.trim_start_matches(r"\\.\");
                if !short.is_empty() {
                    short.to_owned()
                } else {
                    device_str
                }
            });
        monitors.push(MonitorInfo {
            device_name,
            friendly_name,
            width: dm.dmPelsWidth,
            height: dm.dmPelsHeight,
            refresh_hz: dm.dmDisplayFrequency,
            is_primary: device.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE),
        });
    }
    normalize_monitors(&mut monitors);
    monitors
}

#[cfg(not(windows))]
pub fn list_monitors() -> Vec<MonitorInfo> {
    Vec::new()
}

/// Maps GDI device names (`\\.\DISPLAY1`) to Windows Settings friendly names
/// across all active DisplayConfig paths in one query.
#[cfg(windows)]
fn display_config_friendly_names() -> Vec<(String, String)> {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
        GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };

    let (mut path_count, mut mode_count) = (0u32, 0u32);
    // SAFETY: Windows writes the two counts.
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) }.is_err() {
        return Vec::new();
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    // SAFETY: each buffer holds the count passed with it.
    let status = unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        )
    };
    if status.is_err() {
        return Vec::new();
    }
    paths.truncate(path_count as usize);
    paths
        .iter()
        .filter_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: the header gives the type and size of the packet it starts.
            if unsafe { DisplayConfigGetDeviceInfo((&raw mut source).cast()) } != 0 {
                return None;
            }
            let gdi = utf16_until_nul(&source.viewGdiDeviceName);
            if gdi.is_empty() {
                return None;
            }
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: as above.
            (unsafe { DisplayConfigGetDeviceInfo((&raw mut target).cast()) } == 0)
                .then(|| utf16_until_nul(&target.monitorFriendlyDeviceName).trim().to_owned())
                .filter(|name| !name.is_empty())
                .map(|friendly| (gdi, friendly))
        })
        .collect()
}

/// The monitor's own name (the one Windows Settings shows) for the GDI
/// display `gdi` (`\\.\DISPLAY1`). Internal panels often have none.
#[cfg(windows)]
fn monitor_name(gdi: &str) -> Option<String> {
    display_config_friendly_names()
        .into_iter()
        .find(|(device, _)| device.eq_ignore_ascii_case(gdi))
        .map(|(_, friendly)| friendly)
}

/// The text of a fixed-size UTF-16 buffer up to its first NUL.
#[cfg(windows)]
fn utf16_until_nul(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    fn card(vendor: u32, device: u32, vram_mib: u64) -> Adapter {
        Adapter { vendor, device, subsys: 0, revision: 0, vram: vram_mib * MIB, software: false }
    }

    fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz, interlaced: false }
    }

    #[test]
    fn a_gpu_listed_twice_by_a_virtual_display_counts_once() {
        let rtx = Adapter { vendor: 0x10de, device: 0x2482, subsys: 0x4090_1458, revision: 161, vram: 8017 * MIB, software: false };
        let basic_render = Adapter { vendor: 0x1414, device: 0x8c, subsys: 0, revision: 0, vram: 0, software: true };
        assert_eq!(physical_gpus(&[rtx, rtx, basic_render]), [0]);
    }

    #[test]
    fn hybrid_laptops_keep_both_gpus() {
        // Intel's integrated GPUs can report no dedicated memory at all.
        let intel = card(0x8086, 0x9a49, 0);
        let nvidia = card(0x10de, 0x25a0, 4096);
        assert_eq!(physical_gpus(&[nvidia, intel]), [0, 1]);
        let apu = card(0x1002, 0x1638, 512);
        let radeon = card(0x1002, 0x73df, 12272);
        assert_eq!(physical_gpus(&[radeon, apu]), [0, 1]);
        // A virtual display adapter of another vendor, without video memory.
        let virtual_display = card(0x1ab8, 0x0001, 0);
        assert_eq!(physical_gpus(&[nvidia, virtual_display]), [0]);
        assert_eq!(physical_gpus(&[radeon, radeon]), [0]);
    }

    #[test]
    fn refresh_hint_needs_a_clearly_faster_progressive_mode_at_the_same_size() {
        let hd = |hz| mode(1920, 1080, hz);
        let mut modes: Vec<Mode> = [50, 59, 60, 100, 119, 120, 144].into_iter().map(hd).collect();
        modes.push(mode(3440, 1440, 165));
        assert_eq!(faster_refresh(hd(60), &modes), Some(144));
        assert_eq!(faster_refresh(hd(144), &modes), None);
        for (current, best) in [(59, 60), (119, 120), (143, 144), (144, 165), (60, 60)] {
            assert_eq!(faster_refresh(hd(current), &[hd(current), hd(best)]), None, "{current}/{best}");
        }
        assert_eq!(faster_refresh(hd(50), &[hd(50), hd(60)]), Some(60));
        let interlaced = Mode { interlaced: true, ..hd(120) };
        assert_eq!(faster_refresh(hd(60), &[hd(60), interlaced, mode(2560, 1440, 144)]), None);
        assert_eq!(faster_refresh(hd(60), &[]), None);
    }

    #[test]
    fn display_info_reaches_the_frontend_in_camel_case() {
        let monitor = Monitor {
            name: "AOC 24G2".into(),
            current: mode(1920, 1080, 60),
            modes: vec![
                mode(1920, 1080, 60),
                mode(1920, 1080, 144),
                Mode { interlaced: true, ..mode(1920, 1080, 165) },
                mode(2560, 1440, 165),
            ],
        };
        assert_eq!(
            serde_json::to_value(monitor.info()).unwrap(),
            serde_json::json!({ "name": "AOC 24G2", "width": 1920, "height": 1080, "refreshHz": 60, "maxRefreshHz": 144 })
        );
        // Never below the current rate, even when the list lacks it.
        let unlisted = Monitor { modes: Vec::new(), ..monitor };
        assert_eq!(unlisted.info().max_refresh_hz, 60);
        let hardware = Hardware { gpu: None, vendor_id: None, vram_bytes: None, logical_cores: 1, os: String::new(), display: None };
        let json = serde_json::to_value(hardware).unwrap();
        assert_eq!(json.get("display"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn monitor_list_sorts_primary_first_deduplicates_and_serializes_camel_case() {
        let mut monitors = vec![
            MonitorInfo {
                device_name: r"\\.\DISPLAY2".into(),
                friendly_name: "LG UltraGear".into(),
                width: 2560,
                height: 1440,
                refresh_hz: 165,
                is_primary: false,
            },
            MonitorInfo {
                device_name: r"\\.\DISPLAY1".into(),
                friendly_name: "ASUS ROG OLED".into(),
                width: 3440,
                height: 1440,
                refresh_hz: 240,
                is_primary: true,
            },
            MonitorInfo {
                device_name: r"\\.\display2".into(),
                friendly_name: "Duplicate".into(),
                width: 2560,
                height: 1440,
                refresh_hz: 165,
                is_primary: false,
            },
        ];
        normalize_monitors(&mut monitors);
        assert_eq!(monitors.len(), 2);
        assert!(monitors[0].is_primary);
        assert_eq!(monitors[0].device_name, r"\\.\DISPLAY1");
        assert_eq!(monitors[1].device_name, r"\\.\DISPLAY2");
        assert_eq!(
            serde_json::to_value(&monitors[0]).unwrap(),
            serde_json::json!({
                "deviceName": r"\\.\DISPLAY1",
                "friendlyName": "ASUS ROG OLED",
                "width": 3440,
                "height": 1440,
                "refreshHz": 240,
                "isPrimary": true,
            })
        );
    }

    #[cfg(windows)]
    #[test]
    fn live_monitor_enumeration_returns_valid_displays_without_panicking() {
        let monitors = list_monitors();
        for m in &monitors {
            assert!(!m.device_name.is_empty());
            assert!(!m.friendly_name.is_empty());
            assert!(m.width > 0 && m.height > 0);
        }
        if monitors.len() > 1 {
            assert!(monitors[0].is_primary || monitors.iter().all(|m| !m.is_primary));
        }
    }
}
