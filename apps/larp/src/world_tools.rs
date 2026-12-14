//! Runtime In-Game World Controls & Clean HUD (`F10 -> World`, `F11` hotkey).
//!
//! Shares the retail `1.0.2.1` `script_vm` `PLAYER_PED_ID` elected script-thread
//! hook safely in both Singleplayer and Co-op with zero per-frame native overhead
//! when all overrides are set to `Auto` / `Off`:
//! - **Weather override** (`Auto`, `Sunny`, `Clear`, `Overcast`, `Rain`, `Thunder`, `Foggy`):
//!   resolves live GTA VI weather hashes against `WEATHER_TYPES_PTR` and applies
//!   via verified `SET_WEATHER_TYPE` (`0x01F6_A4A5_A6E8_B0E5`), clearing cleanly
//!   via `SET_WEATHER_TYPE_FROZEN(0)` + `CLEAR_WEATHER_TYPE_PERSIST` (`0xECE1_B516_27A2_01A3`)
//!   + `CLEAR_OVERRIDE_WEATHER` (`0x9001_C33C_7F5C_670E`).
//! - **Time of day** (`Auto`, `Dawn (06:00)`, `Noon (12:00)`, `Golden (18:30)`, `Night (23:00)`):
//!   applies live via verified `SET_CLOCK_TIME` (`0x04D2_1127_C5AD_3A60`).
//! - **Clean HUD (`F11`)**: suppresses the title's separate UI/HUD presentation
//!   plane during active gameplay (`larp_gpu::overlay::set_clean_hud`) while
//!   automatically keeping Pause/Map/Main Menu and Absinth's F10 menu visible.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use larp_hle::settings::{
    CLEAN_HUD_HOTKEY_LABEL, WorldMenuHooks, WorldMenuSnapshot, WorldTimeOverride,
    WorldWeatherOverride,
};

use crate::coop::script_vm::{self, ScriptVm, joaat};

/// Re-apply locked time-of-day once every ~60 script frames (~1s at 60 fps)
/// so the clock stays near the chosen preset with negligible script-thread cost.
const TIME_HOLD_INTERVAL_FRAMES: u32 = 60;

#[derive(Debug, Default)]
struct WorldState {
    weather: WorldWeatherOverride,
    time: WorldTimeOverride,
    weather_dirty: bool,
    weather_clear_pending: bool,
    time_dirty: bool,
    time_hold_countdown: u32,
}

impl WorldState {
    fn needs_script_tick(&self) -> bool {
        self.weather != WorldWeatherOverride::Auto
            || self.weather_clear_pending
            || self.time != WorldTimeOverride::Auto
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
        }
        self.needs_script_tick()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TickAction {
    None,
    ApplyWeather(WorldWeatherOverride),
    ClearWeather,
}

impl WorldState {
    /// Computes the exact native actions due on this script-thread frame and
    /// returns `(weather_action, clock_hms, keep_script_vm_active)`.
    fn step_tick(&mut self) -> (TickAction, Option<(u8, u8, u8)>, bool) {
        let weather_action = if self.weather_clear_pending {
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

        (weather_action, clock_hms, self.needs_script_tick())
    }
}

static STATE: Mutex<WorldState> = Mutex::new(WorldState {
    weather: WorldWeatherOverride::Auto,
    time: WorldTimeOverride::Auto,
    weather_dirty: false,
    weather_clear_pending: false,
    time_dirty: false,
    time_hold_countdown: 0,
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
    larp_hle::settings::register_world_menu(WorldMenuHooks {
        snapshot: menu_snapshot,
        set_weather: menu_set_weather,
        set_time: menu_set_time,
        set_clean_hud: menu_set_clean_hud,
    });
    if vm_ready {
        tracing::info!("world tools: F10 World tab and F11 Clean HUD armed (retail 1.0.2.1 script VM ready)");
    } else {
        tracing::info!("world tools: F10 World tab armed (Clean HUD active; weather/time require 1.0.2.1)");
    }
}

/// Unregisters the F10 `World` tab and deactivates script ticks on exit.
pub fn shutdown() {
    script_vm::deactivate_world_tools();
    SCRIPT_VM_READY.store(false, Ordering::Release);
    WEATHER_OVERRIDE_ACTIVE.store(false, Ordering::Release);
    larp_gpu::overlay::set_clean_hud(false);
    larp_hle::settings::unregister_world_menu();
}

fn menu_snapshot() -> WorldMenuSnapshot {
    let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let script_vm_ready = SCRIPT_VM_READY.load(Ordering::Acquire);
    let status_line = if script_vm_ready {
        format!("Live world controls (Singleplayer & Co-op) | Clean HUD: {CLEAN_HUD_HOTKEY_LABEL}")
    } else {
        format!("Clean HUD active ({CLEAN_HUD_HOTKEY_LABEL}) | Weather/Time require retail 1.0.2.1")
    };
    WorldMenuSnapshot {
        status_line,
        weather: st.weather,
        time: st.time,
        clean_hud: larp_gpu::overlay::clean_hud(),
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

fn menu_set_clean_hud(enabled: bool) -> String {
    larp_gpu::overlay::set_clean_hud(enabled);
    if enabled {
        format!("Clean HUD -> On (press {CLEAN_HUD_HOTKEY_LABEL} to restore).")
    } else {
        "Clean HUD -> Off (HUD restored).".to_owned()
    }
}

fn on_script_tick(vm: &ScriptVm) {
    let Ok(mut st) = STATE.try_lock() else {
        return;
    };
    let (weather_action, clock_hms, keep_active) = st.step_tick();
    drop(st);

    match weather_action {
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

    if let Some((h, m, s)) = clock_hms {
        vm.set_clock_time(h, m, s);
    }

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
    fn world_state_has_zero_overhead_when_auto_and_executes_clean_transitions() {
        let mut st = WorldState::default();
        assert!(!st.needs_script_tick());
        assert_eq!(st.step_tick(), (TickAction::None, None, false));

        // Selecting Rain activates script tick and emits one ApplyWeather.
        assert!(st.set_weather(WorldWeatherOverride::Rain));
        assert_eq!(
            st.step_tick(),
            (TickAction::ApplyWeather(WorldWeatherOverride::Rain), None, true)
        );
        // Subsequent frames do NOT spam SET_WEATHER_TYPE again.
        assert_eq!(st.step_tick(), (TickAction::None, None, true));

        // Returning to Auto schedules exactly one ClearWeather then goes dormant!
        assert!(st.set_weather(WorldWeatherOverride::Auto));
        assert_eq!(st.step_tick(), (TickAction::ClearWeather, None, false));
        assert!(!st.needs_script_tick());

        // Selecting Golden time applies immediately, then stays quiet until hold interval elapses.
        assert!(st.set_time(WorldTimeOverride::Golden));
        assert_eq!(st.step_tick(), (TickAction::None, Some((18, 30, 0)), true));
        for _ in 0..TIME_HOLD_INTERVAL_FRAMES {
            assert_eq!(st.step_tick(), (TickAction::None, None, true));
        }
        assert_eq!(st.step_tick(), (TickAction::None, Some((18, 30, 0)), true));

        // Returning time to Auto goes immediately dormant with zero further ticks.
        assert!(!st.set_time(WorldTimeOverride::Auto));
        assert_eq!(st.step_tick(), (TickAction::None, None, false));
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
}
