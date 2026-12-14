//! Runtime In-Game World Controls & Clean HUD (`F10 -> World`, `F11` hotkey).
//!
//! Shares the retail `1.0.2.1` `script_vm` `PLAYER_PED_ID` elected script-thread
//! hook safely in both Singleplayer and Co-op with zero per-frame native overhead
//! when all overrides are set to `Auto` / `Off` and no action is running:
//! - **Weather override** (`Auto`, `Sunny`, `Clear`, `Overcast`, `Rain`, `Thunder`, `Foggy`):
//!   resolves live GTA VI weather hashes against `WEATHER_TYPES_PTR` and applies
//!   via verified `SET_WEATHER_TYPE` (`0x01F6_A4A5_A6E8_B0E5`), clearing cleanly
//!   via `SET_WEATHER_TYPE_FROZEN(0)` + `CLEAR_WEATHER_TYPE_PERSIST` (`0xECE1_B516_27A2_01A3`)
//!   + `CLEAR_OVERRIDE_WEATHER` (`0x9001_C33C_7F5C_670E`).
//! - **Time of day** (`Auto`, `Dawn (06:00)`, `Noon (12:00)`, `Golden (18:30)`, `Night (23:00)`):
//!   applies live via verified `SET_CLOCK_TIME` (`0x04D2_1127_C5AD_3A60`).
//! - **Freeze time** (`Off` / `On`):
//!   pauses/resumes the world clock via verified 1-cell `CLOCK::PAUSE_CLOCK` (`0x6D40_C881_B2E5_A6F3`),
//!   combining cleanly with `Time of day` presets and `F11` Clean HUD.
//! - **Teleport to waypoint & 8 Leonida Location Presets**:
//!   reads active pause-map waypoint (`IS_WAYPOINT_ACTIVE` / `GET_WAYPOINT_COORDS`),
//!   brings the player's current vehicle along (`IS_PED_IN_ANY_VEHICLE` + `GET_VEHICLE_PED_IS_USING`),
//!   streams destination collision (`REQUEST_COLLISION_AT_COORD` + `HAS_COLLISION_LOADED_AROUND_ENTITY`)
//!   before probing ground elevation (`GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD`), and shows a 1.5s toast.
//! - **Quick Actions**:
//!   - **Repair & clean vehicle** (`SET_VEHICLE_FIXED`, normalized `1.0` engine/body/petrol health,
//!     `SET_VEHICLE_UNDRIVEABLE(false)`, `SET_VEHICLE_DIRT_LEVEL(0.0)`, `WASH_DECALS_FROM_VEHICLE`).
//!   - **Clear wanted level** (`CLEAR_PLAYER_WANTED_LEVEL` with 16-byte `PLAYER_PED_ID()`).
//! - **Clean HUD (`F11`)**: suppresses the title's separate UI/HUD presentation
//!   plane during active gameplay (`larp_gpu::overlay::set_clean_hud`) while
//!   automatically keeping Pause/Map/Main Menu and Absinth's F10 menu visible.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use larp_gpu::overlay::{Band, Panel, Row, Span, Tone};
use larp_hle::settings::{
    CLEAN_HUD_HOTKEY_LABEL, SCREENSHOT_HOTKEY_LABEL, WorldFreeCamFov, WorldFreeCamSpeed,
    WorldLocationPreset, WorldMenuHooks, WorldMenuSnapshot, WorldTimeOverride,
    WorldWeatherOverride,
};

use crate::coop::script_vm::{self, Entity, ScriptVm, Vec3, joaat};
use crate::freecam::{self, FreeCamState};

/// Re-apply locked time-of-day / clock pause once every ~60 script frames (~1s at 60 fps)
/// so the clock stays near the chosen preset with negligible script-thread cost.
const TIME_HOLD_INTERVAL_FRAMES: u32 = 60;
/// Wait at least this many script frames after warping to `hold_z` before trusting
/// `HAS_COLLISION_LOADED_AROUND_ENTITY`, avoiding stale collision state from the origin.
const TELEPORT_MIN_STAGE_FRAMES: u32 = 6;
/// Maximum script frames (~8s at 60 fps) to wait for destination collision streaming
/// before landing on the verified fallback elevation.
const TELEPORT_MAX_WAIT_FRAMES: u32 = 480;
const WORLD_TOAST_DURATION: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq)]
struct ActiveTeleport {
    target: [f32; 3],
    hold_z: f32,
    preset_label: Option<&'static str>,
    frames_waited: u32,
    staged: bool,
}

impl ActiveTeleport {
    fn new(target: [f32; 3], preset_label: Option<&'static str>) -> Self {
        Self {
            target,
            hold_z: compute_hold_z(target[2]),
            preset_label,
            frames_waited: 0,
            staged: false,
        }
    }

    fn toast_message(self) -> String {
        match self.preset_label {
            Some(name) => format!("Teleported: {name}"),
            None => "Teleported to waypoint".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TeleportDecision {
    StageAtHold(f32),
    HoldWaiting(f32),
    LandAt(f32),
}

/// Safe streaming hold altitude above destination: holding too high (e.g. 800m) prevents
/// terrain collision from streaming in under `larp`, whereas `max(150, z + 50)` streams
/// destination collision reliably in ~1-3s.
pub fn compute_hold_z(dest_z: f32) -> f32 {
    if dest_z.is_finite() && dest_z > 1.0 {
        (dest_z + 50.0).max(150.0)
    } else {
        150.0
    }
}

/// Fallback landing elevation when collision streaming times out.
pub fn teleport_fallback_z(dest_z: f32, hold_z: f32) -> f32 {
    if dest_z.is_finite() && dest_z > 1.0 {
        dest_z + 1.0
    } else {
        hold_z
    }
}

fn decide_teleport_step(
    tp: &mut ActiveTeleport,
    collision_loaded: bool,
    ground_z: Option<f32>,
) -> TeleportDecision {
    if !tp.staged {
        tp.staged = true;
        tp.frames_waited = 1;
        return TeleportDecision::StageAtHold(tp.hold_z);
    }
    if tp.frames_waited >= TELEPORT_MIN_STAGE_FRAMES
        && collision_loaded
        && let Some(g) = ground_z
        && g.is_finite()
        && (-100.0..=2000.0).contains(&g)
    {
        return TeleportDecision::LandAt(g + 1.0);
    }
    if tp.frames_waited >= TELEPORT_MAX_WAIT_FRAMES {
        return TeleportDecision::LandAt(teleport_fallback_z(tp.target[2], tp.hold_z));
    }
    tp.frames_waited = tp.frames_waited.saturating_add(1);
    TeleportDecision::HoldWaiting(tp.hold_z)
}

#[derive(Debug, Default)]
struct WorldState {
    weather: WorldWeatherOverride,
    time: WorldTimeOverride,
    freeze_time: bool,
    location: WorldLocationPreset,
    weather_dirty: bool,
    weather_clear_pending: bool,
    time_dirty: bool,
    time_hold_countdown: u32,
    freeze_dirty: bool,
    freeze_clear_pending: bool,
    freeze_hold_countdown: u32,
    waypoint_tp_requested: bool,
    repair_vehicle_requested: bool,
    clear_wanted_requested: bool,
    active_teleport: Option<ActiveTeleport>,
    freecam: FreeCamState,
}

impl WorldState {
    fn needs_script_tick(&self) -> bool {
        self.weather != WorldWeatherOverride::Auto
            || self.weather_clear_pending
            || self.time != WorldTimeOverride::Auto
            || self.freeze_time
            || self.freeze_clear_pending
            || self.waypoint_tp_requested
            || self.repair_vehicle_requested
            || self.clear_wanted_requested
            || self.active_teleport.is_some()
            || self.freecam.needs_script_tick()
    }

    fn set_weather(&mut self, next: WorldWeatherOverride) -> bool {
        if self.weather == next {
            return self.needs_script_tick();
        }
        let was_override = self.weather != WorldWeatherOverride::Auto;
        self.weather = next;
        if next == WorldWeatherOverride::Auto {
            self.weather_dirty = false;
            self.weather_clear_pending = was_override;
        } else {
            self.weather_clear_pending = false;
            self.weather_dirty = true;
        }
        self.needs_script_tick()
    }

    fn set_time(&mut self, next: WorldTimeOverride) -> bool {
        if self.time == next {
            return self.needs_script_tick();
        }
        self.time = next;
        if next == WorldTimeOverride::Auto {
            self.time_dirty = false;
            self.time_hold_countdown = 0;
        } else {
            self.time_dirty = true;
            self.time_hold_countdown = TIME_HOLD_INTERVAL_FRAMES;
            if self.freeze_time {
                self.freeze_dirty = true;
            }
        }
        self.needs_script_tick()
    }

    fn set_freeze_time(&mut self, enabled: bool) -> bool {
        if self.freeze_time == enabled {
            return self.needs_script_tick();
        }
        let was_frozen = self.freeze_time;
        self.freeze_time = enabled;
        if enabled {
            self.freeze_clear_pending = false;
            self.freeze_dirty = true;
            self.freeze_hold_countdown = TIME_HOLD_INTERVAL_FRAMES;
        } else {
            self.freeze_dirty = false;
            self.freeze_hold_countdown = 0;
            self.freeze_clear_pending = was_frozen;
        }
        self.needs_script_tick()
    }

    fn request_waypoint_teleport(&mut self) -> bool {
        self.active_teleport = None;
        self.waypoint_tp_requested = true;
        self.needs_script_tick()
    }

    fn request_location_teleport(&mut self, preset: WorldLocationPreset) -> bool {
        self.location = preset;
        self.waypoint_tp_requested = false;
        self.active_teleport = Some(ActiveTeleport::new(
            location_coords(preset),
            Some(preset.label()),
        ));
        self.needs_script_tick()
    }

    fn request_repair_vehicle(&mut self) -> bool {
        self.repair_vehicle_requested = true;
        self.needs_script_tick()
    }

    fn request_clear_wanted(&mut self) -> bool {
        self.clear_wanted_requested = true;
        self.needs_script_tick()
    }

    fn set_freecam(&mut self, enabled: bool) -> bool {
        self.freecam.set_enabled(enabled);
        self.needs_script_tick()
    }

    fn set_freecam_speed(&mut self, speed: WorldFreeCamSpeed) {
        self.freecam.set_speed(speed);
    }

    fn set_freecam_fov(&mut self, fov: WorldFreeCamFov) {
        self.freecam.set_fov(fov);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TickAction {
    None,
    ApplyWeather(WorldWeatherOverride),
    ClearWeather,
}

#[derive(Debug, Clone, PartialEq)]
struct TickPlan {
    weather: TickAction,
    clock_hms: Option<(u8, u8, u8)>,
    freeze_clock: Option<bool>,
    resolve_waypoint: bool,
    repair_vehicle: bool,
    clear_wanted: bool,
    active_teleport: Option<ActiveTeleport>,
    keep_active: bool,
}

impl WorldState {
    /// Computes the exact native actions due on this script-thread frame.
    fn step_tick(&mut self) -> TickPlan {
        let weather = if self.weather_clear_pending {
            self.weather_clear_pending = false;
            TickAction::ClearWeather
        } else if self.weather_dirty && self.weather != WorldWeatherOverride::Auto {
            self.weather_dirty = false;
            TickAction::ApplyWeather(self.weather)
        } else {
            TickAction::None
        };

        let clock_hms = if let Some(hms) = time_override_hms(self.time) {
            if self.time_dirty || self.time_hold_countdown == 0 {
                self.time_dirty = false;
                self.time_hold_countdown = TIME_HOLD_INTERVAL_FRAMES;
                Some(hms)
            } else {
                self.time_hold_countdown = self.time_hold_countdown.saturating_sub(1);
                None
            }
        } else {
            None
        };

        let freeze_clock = if self.freeze_clear_pending {
            self.freeze_clear_pending = false;
            Some(false)
        } else if self.freeze_time {
            if self.freeze_dirty || self.freeze_hold_countdown == 0 {
                self.freeze_dirty = false;
                self.freeze_hold_countdown = TIME_HOLD_INTERVAL_FRAMES;
                Some(true)
            } else {
                self.freeze_hold_countdown = self.freeze_hold_countdown.saturating_sub(1);
                None
            }
        } else {
            None
        };

        let resolve_waypoint = std::mem::take(&mut self.waypoint_tp_requested);
        let repair_vehicle = std::mem::take(&mut self.repair_vehicle_requested);
        let clear_wanted = std::mem::take(&mut self.clear_wanted_requested);
        let active_teleport = self.active_teleport.take();

        TickPlan {
            weather,
            clock_hms,
            freeze_clock,
            resolve_waypoint,
            repair_vehicle,
            clear_wanted,
            active_teleport,
            keep_active: self.needs_script_tick(),
        }
    }
}

static STATE: Mutex<WorldState> = Mutex::new(WorldState {
    weather: WorldWeatherOverride::Auto,
    time: WorldTimeOverride::Auto,
    freeze_time: false,
    location: WorldLocationPreset::OceanBeach,
    weather_dirty: false,
    weather_clear_pending: false,
    time_dirty: false,
    time_hold_countdown: 0,
    freeze_dirty: false,
    freeze_clear_pending: false,
    freeze_hold_countdown: 0,
    waypoint_tp_requested: false,
    repair_vehicle_requested: false,
    clear_wanted_requested: false,
    active_teleport: None,
    freecam: FreeCamState::new(),
});
static SCRIPT_VM_READY: AtomicBool = AtomicBool::new(false);
static WEATHER_OVERRIDE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Candidate GTA VI weather names per preset (ordered by visual fidelity;
/// resolved at runtime against retail `WEATHER_TYPES_PTR` before falling back
/// to the primary `joaat` hash).
pub fn weather_candidates(preset: WorldWeatherOverride) -> &'static [&'static str] {
    match preset {
        WorldWeatherOverride::Auto => &[],
        WorldWeatherOverride::Sunny => &["sunny", "extrasunny"],
        WorldWeatherOverride::Clear => &["clear", "clearing", "sunny"],
        WorldWeatherOverride::Overcast => &["overcast", "overcast_light", "clouds", "cloudy"],
        WorldWeatherOverride::Rain => &["rain", "shower", "drizzle"],
        // Base type 10 ("thunderstorm") carries both lightning and falling rain in 1.0.2.1.
        WorldWeatherOverride::Thunder => &["thunderstorm", "thunder", "tropicalstorm", "rain"],
        WorldWeatherOverride::Foggy => &["foggy", "fog", "misty", "mist"],
    }
}

/// Primary verified GTA VI weather hash for a non-`Auto` override preset.
pub fn primary_weather_hash(preset: WorldWeatherOverride) -> Option<u32> {
    weather_candidates(preset).first().map(|&name| joaat(name))
}

/// Target `(hour, minute, second)` for a non-`Auto` time-of-day override preset.
pub const fn time_override_hms(preset: WorldTimeOverride) -> Option<(u8, u8, u8)> {
    match preset {
        WorldTimeOverride::Auto => None,
        WorldTimeOverride::Dawn => Some((6, 0, 0)),
        WorldTimeOverride::Noon => Some((12, 0, 0)),
        WorldTimeOverride::Golden => Some((18, 30, 0)),
        WorldTimeOverride::Night => Some((23, 0, 0)),
    }
}

/// Verified retail `1.0.2.1` Leonida / Vice City world coordinates (`[x, y, z]`)
/// extracted from retail `1.0.2.1` script landmark records (`2df2f9204443fc32.zdatb`).
pub const fn location_coords(preset: WorldLocationPreset) -> [f32; 3] {
    match preset {
        WorldLocationPreset::OceanBeach => [-472.6, 1238.4, 8.14],
        WorldLocationPreset::ViceBeach => [1959.5, 1587.9, 4.50],
        WorldLocationPreset::DowntownViceCity => [-510.0, -458.5, 4.54],
        WorldLocationPreset::VciaAirport => [-3764.1, -421.5, 9.27],
        WorldLocationPreset::VcOceanarium => [-54.2, -1695.4, 5.80],
        WorldLocationPreset::LeonidaKeys => [-2351.3, -5523.4, 5.99],
        WorldLocationPreset::PortGellhorn => [-5366.9, 3480.4, 66.80],
        WorldLocationPreset::MountKalaga => [-2787.9, 7371.3, 70.34],
    }
}

/// True while a user-selected F10 weather override is active so `weather.rs`'s
/// 120-second free-roam watchdog does not clear the user's chosen weather.
pub fn weather_override_active() -> bool {
    WEATHER_OVERRIDE_ACTIVE.load(Ordering::Acquire)
}

/// Installs the runtime World Tools hook (`script_vm` shared with Co-op) and
/// registers the F10 `World` tab. Safe to call in both Singleplayer and Co-op.
pub fn install(blake3_hex: &str, base: usize, size_of_image: usize) {
    let vm_ready = script_vm::install_world_tools(blake3_hex, base, size_of_image, on_script_tick);
    SCRIPT_VM_READY.store(vm_ready, Ordering::Release);
    WEATHER_OVERRIDE_ACTIVE.store(false, Ordering::Release);
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = WorldState::default();
    larp_hle::settings::register_world_menu(WorldMenuHooks {
        snapshot: menu_snapshot,
        set_weather: menu_set_weather,
        set_time: menu_set_time,
        set_freeze_time: menu_set_freeze_time,
        set_clean_hud: menu_set_clean_hud,
        set_freecam: menu_set_freecam,
        set_freecam_speed: menu_set_freecam_speed,
        set_freecam_fov: menu_set_freecam_fov,
        take_screenshot: menu_take_screenshot,
        teleport_waypoint: menu_teleport_waypoint,
        teleport_location: menu_teleport_location,
        repair_vehicle: menu_repair_vehicle,
        clear_wanted: menu_clear_wanted,
    });
    if vm_ready {
        tracing::info!("world tools: F10 World + Photo-Studio Pro tab, F11 Clean HUD, and F12 PNG capture armed (retail 1.0.2.1 script VM ready)");
    } else {
        tracing::info!("world tools: F10 World tab armed (Clean HUD + F12 PNG capture active; script tools require 1.0.2.1)");
    }
}

/// Unregisters the F10 `World` tab and deactivates script ticks on exit.
pub fn shutdown() {
    script_vm::deactivate_world_tools();
    SCRIPT_VM_READY.store(false, Ordering::Release);
    WEATHER_OVERRIDE_ACTIVE.store(false, Ordering::Release);
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        freecam::shutdown_cleanup(&mut st.freecam);
        *st = WorldState::default();
    }
    larp_gpu::overlay::set_clean_hud(false);
    larp_hle::settings::unregister_world_menu();
}

fn show_world_toast(text: impl Into<String>, tone: Tone) {
    let text = text.into();
    let columns = (text.chars().count() as u16).saturating_add(4).max(20);
    let panel = Panel {
        columns,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span { column: 2, text, tone }],
        }],
    };
    larp_gpu::overlay::show_timed_toast(panel, WORLD_TOAST_DURATION);
}

fn menu_snapshot() -> WorldMenuSnapshot {
    let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let script_vm_ready = SCRIPT_VM_READY.load(Ordering::Acquire);
    let status_line = if script_vm_ready {
        format!("Photo-Studio & World | HUD: {CLEAN_HUD_HOTKEY_LABEL} | Shot: {SCREENSHOT_HOTKEY_LABEL}")
    } else {
        format!("HUD: {CLEAN_HUD_HOTKEY_LABEL} | Shot: {SCREENSHOT_HOTKEY_LABEL} | Script tools need 1.0.2.1")
    };
    WorldMenuSnapshot {
        status_line,
        weather: st.weather,
        time: st.time,
        freeze_time: st.freeze_time,
        clean_hud: larp_gpu::overlay::clean_hud(),
        freecam: st.freecam.requested,
        freecam_speed: st.freecam.speed,
        freecam_fov: st.freecam.fov,
        location: st.location,
        script_vm_ready,
    }
}

fn menu_set_weather(next: WorldWeatherOverride) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Weather override requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_weather(next)
    };
    WEATHER_OVERRIDE_ACTIVE.store(next != WorldWeatherOverride::Auto, Ordering::Release);
    script_vm::set_world_tools_active(active);
    if next == WorldWeatherOverride::Auto {
        "Weather -> Auto (game cycle restored).".to_owned()
    } else {
        format!("Weather -> {} (applying live).", next.label())
    }
}

fn menu_set_time(next: WorldTimeOverride) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Time of day override requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_time(next)
    };
    script_vm::set_world_tools_active(active);
    if next == WorldTimeOverride::Auto {
        "Time of day -> Auto (normal clock resumed).".to_owned()
    } else {
        format!("Time of day -> {} (holding live).", next.label())
    }
}

fn menu_set_freeze_time(enabled: bool) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Freeze time requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_freeze_time(enabled)
    };
    script_vm::set_world_tools_active(active);
    if enabled {
        "Freeze time -> On (clock paused via PAUSE_CLOCK).".to_owned()
    } else {
        "Freeze time -> Off (clock resumed).".to_owned()
    }
}

fn menu_set_clean_hud(enabled: bool) -> String {
    larp_gpu::overlay::set_clean_hud(enabled);
    if enabled {
        format!("Clean HUD -> On (press {CLEAN_HUD_HOTKEY_LABEL} to restore).")
    } else {
        "Clean HUD -> Off (HUD restored).".to_owned()
    }
}

fn menu_set_freecam(enabled: bool) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Free-Cam requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_freecam(enabled)
    };
    script_vm::set_world_tools_active(active);
    if enabled {
        "Free-Cam -> On (close F10 to fly: WASD, Space/Ctrl, Arrows/mouse, Q/E/R).".to_owned()
    } else {
        "Free-Cam -> Off (restoring gameplay camera).".to_owned()
    }
}

fn menu_set_freecam_speed(speed: WorldFreeCamSpeed) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Free-Cam requires retail GTA VI 1.0.2.1.".to_owned();
    }
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_freecam_speed(speed);
    }
    format!("Free-Cam speed -> {} (Shift 3x, Alt 0.25x).", speed.label())
}

fn menu_set_freecam_fov(fov: WorldFreeCamFov) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Free-Cam requires retail GTA VI 1.0.2.1.".to_owned();
    }
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.set_freecam_fov(fov);
    }
    format!("Free-Cam FOV -> {} deg.", fov.label())
}

fn menu_take_screenshot() -> String {
    larp_hle::settings::trigger_screenshot_hotkey();
    format!("Capturing lossless PNG screenshot ({SCREENSHOT_HOTKEY_LABEL})...")
}

fn menu_teleport_waypoint() -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Waypoint teleport requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.request_waypoint_teleport()
    };
    script_vm::set_world_tools_active(active);
    "Teleporting to waypoint...".to_owned()
}

fn menu_teleport_location(preset: WorldLocationPreset) -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Location presets require retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.request_location_teleport(preset)
    };
    script_vm::set_world_tools_active(active);
    format!("Teleporting: {}...", preset.label())
}

fn menu_repair_vehicle() -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Vehicle repair requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.request_repair_vehicle()
    };
    script_vm::set_world_tools_active(active);
    "Repairing & cleaning current vehicle...".to_owned()
}

fn menu_clear_wanted() -> String {
    if !SCRIPT_VM_READY.load(Ordering::Acquire) {
        return "Clear wanted level requires retail GTA VI 1.0.2.1.".to_owned();
    }
    let active = {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.request_clear_wanted()
    };
    script_vm::set_world_tools_active(active);
    "Clearing wanted level...".to_owned()
}

fn active_mover(vm: &ScriptVm, ped: Entity) -> Entity {
    if vm.is_ped_in_any_vehicle(ped) {
        let veh = vm.get_vehicle_ped_is_using(ped);
        if vm.does_entity_exist(veh) {
            return veh;
        }
    }
    ped
}

fn probe_ground_z(vm: &ScriptVm, target: [f32; 3], hold_z: f32) -> Option<f32> {
    let [x, y, z] = target;
    let is_valid = |g: f32| g.is_finite() && (-100.0..=2000.0).contains(&g);
    if z.is_finite() && z > 1.0 {
        let local_probe = (z + 60.0).max(hold_z);
        if let Some(g) = vm.get_ground_z_for_3d_coord(Vec3::new(x, y, local_probe))
            && is_valid(g)
        {
            return Some(g);
        }
    }
    vm.get_ground_z_for_3d_coord(Vec3::new(x, y, 1000.0))
        .filter(|&g| is_valid(g))
}

fn execute_repair_vehicle(vm: &ScriptVm) {
    let ped = vm.player_ped_id();
    if vm.does_entity_exist(ped) && vm.is_ped_in_any_vehicle(ped) {
        let veh = vm.get_vehicle_ped_is_using(ped);
        if vm.does_entity_exist(veh) {
            vm.repair_and_clean_vehicle(veh);
            show_world_toast("Vehicle repaired", Tone::Now);
            tracing::info!("world tools: repaired and cleaned current vehicle");
            return;
        }
    }
    show_world_toast("Not in a vehicle", Tone::Later);
}

fn execute_clear_wanted(vm: &ScriptVm) {
    let ped = vm.player_ped_id();
    if vm.does_entity_exist(ped) {
        vm.clear_player_wanted_level(ped);
        show_world_toast("Wanted level cleared", Tone::Now);
        tracing::info!("world tools: cleared player wanted level");
    }
}

/// Executes one frame of an active collision-streamed teleport. Returns `Some(tp)`
/// while still streaming destination collision, or `None` once landed or aborted.
fn step_teleport_on_vm(vm: &ScriptVm, mut tp: ActiveTeleport) -> Option<ActiveTeleport> {
    let ped = vm.player_ped_id();
    if !vm.does_entity_exist(ped) {
        return None;
    }
    let mover = active_mover(vm, ped);
    let [x, y, _] = tp.target;
    vm.request_collision_at_coord(Vec3::new(x, y, tp.hold_z));

    let (collision_loaded, ground_z) = if tp.staged && tp.frames_waited >= TELEPORT_MIN_STAGE_FRAMES {
        let loaded = vm.has_collision_loaded_around_entity(mover);
        // Only invoke GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD once collision is loaded
        // around the entity; calling it on unstreamed terrain can fault on 1.0.2.1.
        let g = if loaded {
            probe_ground_z(vm, tp.target, tp.hold_z)
        } else {
            None
        };
        (loaded, g)
    } else {
        (false, None)
    };

    match decide_teleport_step(&mut tp, collision_loaded, ground_z) {
        TeleportDecision::StageAtHold(z) | TeleportDecision::HoldWaiting(z) => {
            vm.set_entity_coords_no_offset(mover, Vec3::new(x, y, z));
            vm.set_entity_velocity(mover, Vec3::default());
            Some(tp)
        }
        TeleportDecision::LandAt(z) => {
            vm.set_entity_coords_no_offset(mover, Vec3::new(x, y, z));
            vm.set_entity_velocity(mover, Vec3::default());
            let toast = tp.toast_message();
            show_world_toast(&toast, Tone::Now);
            tracing::info!(
                dest_x = x,
                dest_y = y,
                land_z = z,
                waited_frames = tp.frames_waited,
                label = tp.preset_label.unwrap_or("waypoint"),
                "world tools: teleport landed"
            );
            None
        }
    }
}

fn on_script_tick(vm: &ScriptVm) {
    let Ok(mut st) = STATE.try_lock() else {
        return;
    };
    let plan = st.step_tick();
    drop(st);

    match plan.weather {
        TickAction::None => {}
        TickAction::ClearWeather => {
            vm.clear_weather_override();
            tracing::info!("world tools: cleared weather override (Auto)");
        }
        TickAction::ApplyWeather(preset) => {
            let candidates = weather_candidates(preset);
            // SAFETY: running on the elected script thread of retail 1.0.2.1.
            let resolved = unsafe { crate::rain::resolve_weather_hash(vm.base(), candidates) }
                .or_else(|| primary_weather_hash(preset));
            if let Some(hash) = resolved {
                vm.set_weather_type_now_persist(hash, true);
                tracing::info!(
                    preset = preset.label(),
                    hash = format!("{hash:#010x}"),
                    "world tools: applied weather override"
                );
            }
        }
    }

    if let Some((h, m, s)) = plan.clock_hms {
        vm.set_clock_time(h, m, s);
    }

    if let Some(paused) = plan.freeze_clock {
        vm.pause_clock(paused);
    }

    if plan.repair_vehicle {
        execute_repair_vehicle(vm);
    }

    if plan.clear_wanted {
        execute_clear_wanted(vm);
    }

    let mut teleport = plan.active_teleport;
    if plan.resolve_waypoint {
        if let Some(wp) = vm.get_waypoint_coords() {
            teleport = Some(ActiveTeleport::new(wp.to_array(), None));
        } else {
            show_world_toast("No waypoint set", Tone::Later);
        }
    }

    let remaining_teleport = teleport.and_then(|tp| step_teleport_on_vm(vm, tp));

    let keep_active = if let Ok(mut st) = STATE.try_lock() {
        if st.freecam.needs_script_tick() {
            freecam::tick_on_vm(vm, &mut st.freecam);
        }
        if let Some(tp) = remaining_teleport
            && st.active_teleport.is_none()
            && !st.waypoint_tp_requested
        {
            st.active_teleport = Some(tp);
        }
        st.needs_script_tick()
    } else {
        plan.keep_active || remaining_teleport.is_some()
    };

    if !keep_active {
        script_vm::set_world_tools_active(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weather_presets_resolve_to_verified_gta6_hashes() {
        assert_eq!(primary_weather_hash(WorldWeatherOverride::Auto), None);
        assert_eq!(primary_weather_hash(WorldWeatherOverride::Sunny), Some(0x614A_1F91));
        assert_eq!(primary_weather_hash(WorldWeatherOverride::Rain), Some(0x54A6_9840));
        assert_eq!(primary_weather_hash(WorldWeatherOverride::Thunder), Some(0x7C1C_4A13));
        for preset in WorldWeatherOverride::ALL {
            if preset != WorldWeatherOverride::Auto {
                assert!(primary_weather_hash(preset).is_some_and(|h| h != 0), "{preset:?}");
                assert!(!weather_candidates(preset).is_empty(), "{preset:?}");
            }
        }
    }

    #[test]
    fn time_presets_match_expected_clock_hours_and_minutes() {
        assert_eq!(time_override_hms(WorldTimeOverride::Auto), None);
        assert_eq!(time_override_hms(WorldTimeOverride::Dawn), Some((6, 0, 0)));
        assert_eq!(time_override_hms(WorldTimeOverride::Noon), Some((12, 0, 0)));
        assert_eq!(time_override_hms(WorldTimeOverride::Golden), Some((18, 30, 0)));
        assert_eq!(time_override_hms(WorldTimeOverride::Night), Some((23, 0, 0)));
    }

    #[test]
    fn location_presets_have_eight_distinct_verified_leonida_coordinates() {
        assert_eq!(WorldLocationPreset::ALL.len(), 8);
        let mut coords = Vec::new();
        for preset in WorldLocationPreset::ALL {
            let [x, y, z] = location_coords(preset);
            assert!(x.is_finite() && y.is_finite() && z.is_finite(), "{preset:?}");
            assert!(x.abs() < 10_000.0 && y.abs() < 10_000.0, "{preset:?} out of bounds");
            assert!(z > 1.0 && z < 200.0, "{preset:?} unexpected elevation {z}");
            assert!(!preset.label().is_empty());
            coords.push((preset, [x, y, z]));
        }
        for i in 0..coords.len() {
            for j in (i + 1)..coords.len() {
                let a = coords[i].1;
                let b = coords[j].1;
                let dist_sq = (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
                assert!(dist_sq > 100.0, "presets {:?} and {:?} overlap", coords[i].0, coords[j].0);
            }
        }
    }

    #[test]
    fn world_state_has_zero_overhead_when_idle_and_handles_v2_transitions() {
        let mut st = WorldState::default();
        assert!(!st.needs_script_tick());
        let idle = st.step_tick();
        assert_eq!(idle.weather, TickAction::None);
        assert_eq!(idle.clock_hms, None);
        assert_eq!(idle.freeze_clock, None);
        assert!(!idle.keep_active);

        // Selecting Rain activates script tick and emits one ApplyWeather.
        assert!(st.set_weather(WorldWeatherOverride::Rain));
        let p = st.step_tick();
        assert_eq!(p.weather, TickAction::ApplyWeather(WorldWeatherOverride::Rain));
        assert!(p.keep_active);
        // Subsequent frames do NOT spam SET_WEATHER_TYPE again.
        let p2 = st.step_tick();
        assert_eq!(p2.weather, TickAction::None);
        assert!(p2.keep_active);

        // Returning to Auto schedules exactly one ClearWeather then goes dormant.
        assert!(st.set_weather(WorldWeatherOverride::Auto));
        let pc = st.step_tick();
        assert_eq!(pc.weather, TickAction::ClearWeather);
        assert!(!pc.keep_active);
        assert!(!st.needs_script_tick());

        // Freeze Time pairs cleanly with Golden Hour time preset, then unpauses cleanly once.
        assert!(st.set_freeze_time(true));
        let pf = st.step_tick();
        assert_eq!(pf.freeze_clock, Some(true));
        assert!(pf.keep_active);

        assert!(st.set_time(WorldTimeOverride::Golden));
        let pt = st.step_tick();
        assert_eq!(pt.clock_hms, Some((18, 30, 0)));
        assert_eq!(pt.freeze_clock, Some(true));
        assert!(pt.keep_active);

        // Quiet frames between hold intervals emit no redundant native calls.
        for _ in 0..TIME_HOLD_INTERVAL_FRAMES {
            let q = st.step_tick();
            assert_eq!(q.clock_hms, None);
            assert_eq!(q.freeze_clock, None);
            assert!(q.keep_active);
        }
        let ph = st.step_tick();
        assert_eq!(ph.clock_hms, Some((18, 30, 0)));
        assert_eq!(ph.freeze_clock, Some(true));

        // Disabling time + freeze emits exactly one PAUSE_CLOCK(false) and returns to dormant.
        assert!(st.set_time(WorldTimeOverride::Auto));
        assert!(st.set_freeze_time(false));
        let pu = st.step_tick();
        assert_eq!(pu.clock_hms, None);
        assert_eq!(pu.freeze_clock, Some(false));
        assert!(!pu.keep_active);
        assert!(!st.needs_script_tick());

        // One-shot quick actions activate for a single tick then immediately return dormant.
        assert!(st.request_repair_vehicle());
        assert!(st.request_clear_wanted());
        assert!(st.request_waypoint_teleport());
        let qa = st.step_tick();
        assert!(qa.repair_vehicle);
        assert!(qa.clear_wanted);
        assert!(qa.resolve_waypoint);
        assert!(!qa.keep_active);
        assert!(!st.needs_script_tick());

        // Location preset stores selected preset and queues staged teleport.
        assert!(st.request_location_teleport(WorldLocationPreset::MountKalaga));
        assert_eq!(st.location, WorldLocationPreset::MountKalaga);
        let pl = st.step_tick();
        let tp = pl.active_teleport.expect("active teleport queued");
        assert_eq!(tp.target, location_coords(WorldLocationPreset::MountKalaga));
        assert_eq!(tp.toast_message(), "Teleported: Mount Kalaga");
    }

    #[test]
    fn teleport_state_machine_stages_waits_for_collision_and_falls_back_safely() {
        // Hold altitude clamping matches verified larp collision streaming bounds.
        assert_eq!(compute_hold_z(0.0), 150.0);
        assert_eq!(compute_hold_z(8.14), 150.0);
        assert_eq!(compute_hold_z(120.0), 170.0);
        assert_eq!(teleport_fallback_z(8.14, 150.0), 9.14);
        assert_eq!(teleport_fallback_z(0.0, 150.0), 150.0);

        // Waypoint teleport: stages on frame 0, ignores early collision before min stage frames,
        // then lands at ground_z + 1.0 once collision is loaded.
        let mut wp = ActiveTeleport::new([100.0, 200.0, 0.0], None);
        assert_eq!(wp.toast_message(), "Teleported to waypoint");
        assert_eq!(decide_teleport_step(&mut wp, true, Some(12.0)), TeleportDecision::StageAtHold(150.0));
        for _ in 1..TELEPORT_MIN_STAGE_FRAMES {
            assert_eq!(
                decide_teleport_step(&mut wp, true, Some(12.0)),
                TeleportDecision::HoldWaiting(150.0)
            );
        }
        // Collision not ready yet -> keep holding.
        assert_eq!(
            decide_teleport_step(&mut wp, false, None),
            TeleportDecision::HoldWaiting(150.0)
        );
        // Collision ready + valid ground Z -> land at ground + 1.0m.
        assert_eq!(
            decide_teleport_step(&mut wp, true, Some(14.5)),
            TeleportDecision::LandAt(15.5)
        );

        // Timeout fallback for known landmark lands at verified target_z + 1.0m.
        let mut lm = ActiveTeleport::new(location_coords(WorldLocationPreset::OceanBeach), Some("Ocean Beach"));
        assert_eq!(decide_teleport_step(&mut lm, false, None), TeleportDecision::StageAtHold(150.0));
        lm.frames_waited = TELEPORT_MAX_WAIT_FRAMES;
        assert_eq!(decide_teleport_step(&mut lm, false, None), TeleportDecision::LandAt(9.14));
    }

    #[test]
    fn clean_hud_menu_callback_updates_gpu_overlay_state() {
        let msg_on = menu_set_clean_hud(true);
        assert!(larp_gpu::overlay::clean_hud());
        assert!(msg_on.contains(CLEAN_HUD_HOTKEY_LABEL));
        let msg_off = menu_set_clean_hud(false);
        assert!(!larp_gpu::overlay::clean_hud());
        assert!(msg_off.contains("Off"));
    }

    #[test]
    fn freecam_and_screenshot_world_state_hooks_keep_idle_zero_overhead() {
        let mut st = WorldState::default();
        assert!(!st.needs_script_tick());
        assert!(st.set_freecam(true));
        assert!(st.needs_script_tick());
        st.set_freecam_speed(WorldFreeCamSpeed::Turbo);
        st.set_freecam_fov(WorldFreeCamFov::Fov95);
        assert_eq!(st.freecam.speed, WorldFreeCamSpeed::Turbo);
        assert_eq!(st.freecam.fov, WorldFreeCamFov::Fov95);
        assert!(st.freecam.fov_dirty);
        assert!(!st.set_freecam(false));
        assert!(!st.needs_script_tick());

        let msg = menu_take_screenshot();
        assert!(msg.contains(SCREENSHOT_HOTKEY_LABEL));
    }
}
