//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). The menu takes the input
//! while open and through release of the closing press. Other held inputs
//! can delay handoff only briefly. Drawn by `larp_gpu::overlay`.

mod fov;

use std::time::{Duration, Instant};

use larp_game::settings::{Page, Target, When};
use larp_gpu::overlay::{self, Band, LocationMode, Panel, Row, Span, Tone};

use crate::modules::gameinput::mnk;
use crate::vehicle::AutoCenterMode;

use super::{
    Pick, QUEUED, State, WorldFreeCamFov, WorldFreeCamSpeed, WorldLocationPreset,
    WorldTimeOverride, WorldWeatherOverride, file, save_choice, save_key, state,
};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// F7 switches the `first_person` option even when the menu is closed.
pub const FIRST_PERSON: u32 = 0x200;
/// Keep each host slot and the selected HID input distinct from Escape
/// until we compute navigation edges. Only the closing sources get a hold.
pub(crate) const PAD_BACK: u32 = 0x400;
pub(crate) const BACK_PADS: usize = 5;
pub(crate) const SCRIPT_BACK: u32 = PAD_BACK << BACK_PADS;
const BACK_SOURCES: u32 = BACK | SCRIPT_BACK | (((1 << BACK_PADS) - 1) * PAD_BACK);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BackPads {
    pub held: u32,
    pub ids: [u64; BACK_PADS],
}

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Bound the wait for neutral input after closing (#1078, @oVolkra's #1118).
const SWALLOW_MAX: Duration = Duration::from_secs(2);

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
const LABEL_AT: u16 = 2;
const VALUE_AT: u16 = 34;
const WHEN_AT: u16 = 60;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

const PAGES: [Page; 2] = [Page::Picture, Page::Untested];
const CONTROLS_PAGE: usize = 2;
const MAX_PAGES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Picture = 0,
    Untested = 1,
    Controls = 2,
    World = 3,
    Coop = 4,
}

impl Tab {
    const fn label(self) -> &'static str {
        match self {
            Self::Picture => "Picture",
            Self::Untested => "Untested",
            Self::Controls => "Controls",
            Self::World => "World",
            Self::Coop => "Co-op",
        }
    }
}

fn active_tabs() -> Vec<Tab> {
    let mut tabs = vec![Tab::Picture, Tab::Untested, Tab::Controls];
    if super::world_menu().is_some() {
        tabs.push(Tab::World);
    }
    if super::coop_menu().is_some() {
        tabs.push(Tab::Coop);
    }
    tabs
}

fn page_count() -> usize {
    active_tabs().len()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingRow {
    Opt(usize),
    PerfOverlayLoc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorldRow {
    Weather,
    Time,
    FreezeTime,
    CleanHud,
    FreeCam,
    FreeCamSpeed,
    FreeCamFov,
    TakeScreenshot,
    TeleportWaypoint,
    LocationPreset,
    RepairVehicle,
    ClearWanted,
}

const WORLD_ROWS: [WorldRow; 12] = [
    WorldRow::Weather,
    WorldRow::Time,
    WorldRow::FreezeTime,
    WorldRow::CleanHud,
    WorldRow::FreeCam,
    WorldRow::FreeCamSpeed,
    WorldRow::FreeCamFov,
    WorldRow::TakeScreenshot,
    WorldRow::TeleportWaypoint,
    WorldRow::LocationPreset,
    WorldRow::RepairVehicle,
    WorldRow::ClearWanted,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoopRow {
    Hud,
    WorldSync,
    TeleportToPeer,
}

const COOP_ROWS: [CoopRow; 3] = [
    CoopRow::Hud,
    CoopRow::WorldSync,
    CoopRow::TeleportToPeer,
];

const AIM_SENS_STEPS: &[f32] = &[
    0.0004, 0.0006, 0.0008, 0.0010, 0.0012, 0.0015, 0.0018, 0.0022, 0.0026, 0.0030, 0.0040, 0.0050,
    0.0060,
];

const STICK_SENS_STEPS: &[f32] = &[0.045, 0.075, 0.100, 0.135, 0.175, 0.220, 0.280, 0.350];

#[derive(Clone, Copy, Debug)]
enum ControlRow {
    AimSensitivity,
    StickSensitivity,
    InvertY,
    SprintMode,
    KeyboardDriving,
    VehicleAutoCenter,
    NativeActions,
    AircraftBumperYaw,
    WheelWeaponSwitch,
    AutoPadLayout,
    PromptStyle,
    Bind(usize),
    ResetDefaults,
}

fn control_rows() -> Vec<ControlRow> {
    let mut rows = vec![
        ControlRow::AimSensitivity,
        ControlRow::StickSensitivity,
        ControlRow::InvertY,
        ControlRow::SprintMode,
        ControlRow::KeyboardDriving,
        ControlRow::VehicleAutoCenter,
        ControlRow::NativeActions,
        ControlRow::AircraftBumperYaw,
        ControlRow::WheelWeaponSwitch,
        ControlRow::AutoPadLayout,
        ControlRow::PromptStyle,
    ];
    for i in 0..mnk::CONTROLS.len() {
        rows.push(ControlRow::Bind(i));
    }
    rows.push(ControlRow::ResetDefaults);
    rows
}

fn nearest_idx(steps: &[f32], cur: f32) -> usize {
    steps
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - cur).abs().total_cmp(&(*b - cur).abs()))
        .map_or(0, |(i, _)| i)
}

#[derive(Debug)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
    /// A key already down when capture starts is not the player's next press.
    ignored: Vec<u8>,
}

impl Rebind {
    fn next_key(&mut self, raw_vks: &[u8]) -> Option<u8> {
        self.ignored.retain(|key| raw_vks.contains(key));
        let mut fresh = raw_vks.iter().copied().filter(|vk| *vk != 0 && !self.ignored.contains(vk));
        fresh.clone().find(|&vk| !matches!(vk, 0x10..=0x12 | 0xA0..=0xA5)).or_else(|| fresh.next())
    }
}

struct CloseHold {
    /// Only closing buttons held continuously since close can outlast the deadline.
    sources: u32,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; MAX_PAGES],
    top: [usize; MAX_PAGES],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default on settings pages).
    edit: Option<usize>,
    /// Present only while the FOV row is visible in the Picture panel.
    slider: Option<fov::Slider>,
    /// While listening for a key or Mouse1..Mouse5 click to rebind.
    rebind: Option<Rebind>,
    /// What was held at the last poll.
    held: u32,
    back_ids: [u64; BACK_PADS],
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    swallow: Option<CloseHold>,
    /// A line for the next panel (status / feedback note).
    note: Option<String>,
}

/// The options of settings page `page`, by index into the state's: not one given
/// at the launch alone.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == PAGES[page] && !s.opts[i].def.at_launch() && !s.opts[i].def.ini_only())
        .collect()
}

/// Rows rendered on a settings page (`Picture` includes the live `F9 location` row
/// immediately after `Performance overlay opacity`).
fn setting_rows(s: &State, page: usize) -> Vec<SettingRow> {
    let opts = on_page(s, page);
    let mut rows: Vec<SettingRow> = opts.into_iter().map(SettingRow::Opt).collect();
    if PAGES[page] == Page::Picture {
        if let Some(pos) = rows
            .iter()
            .position(|r| matches!(r, SettingRow::Opt(i) if s.opts[*i].def.target == Target::PanelOpacity))
        {
            rows.insert(pos + 1, SettingRow::PerfOverlayLoc);
        } else {
            rows.push(SettingRow::PerfOverlayLoc);
        }
    }
    rows
}

fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Hide Native (and custom scales above 77% Ultra Quality) when the active
/// profile, output or backend cannot use native-budgeted scales. Recheck on
/// confirmation too, in case the backend changed while editing.
fn hidden(def: &larp_game::settings::Setting, index: usize) -> bool {
    if def.target != Target::UpscalerScale {
        return false;
    }
    let Some(scale) = super::pick_value(def, pick(index)) else {
        return false;
    };
    !larp_gpu::dlss::native_available() && scale > 0.77 + 1e-6
}

/// The next choice from `from` by `step` (1 or `n - 1`) of `n`, past those
/// the menu leaves out.
fn step_choice(def: &larp_game::settings::Setting, from: usize, step: usize, n: usize) -> usize {
    let mut at = from;
    for _ in 0..n {
        at = (at + step) % n;
        if !hidden(def, at) {
            break;
        }
    }
    at
}

/// The menu's share of a poll of the input (without raw keyboard keys).
pub fn input(held: u32, anything: bool) -> bool {
    input_with_keys(held, anything, &[])
}

/// The menu's share of a poll of the input: `held` actions, `anything` pressed,
/// and `raw_vks` (currently held keyboard virtual keys for live key rebinding).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_keys(held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    input_with_pad_ids(held, anything, raw_vks, [0; BACK_PADS])
}

pub(crate) fn input_with_pad_ids(held: u32, anything: bool, raw_vks: &[u8], ids: [u64; BACK_PADS]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    poll_with_pad_ids(s, held, anything, raw_vks, ids)
}

fn poll_with_pad_ids(s: &mut State, held: u32, anything: bool, raw_vks: &[u8], ids: [u64; BACK_PADS]) -> bool {
    // Retire a replaced connection permanently, even if it returns during grace.
    // Leave the navigation mask alone so uninterrupted B is still one Back edge.
    if let Some(hold) = &mut s.menu.swallow {
        for (slot, (&old, &new)) in s.menu.back_ids.iter().zip(&ids).enumerate() {
            if old != new {
                hold.sources &= !(PAD_BACK << slot);
            }
        }
    }
    s.menu.back_ids = ids;
    poll(s, held, anything, raw_vks)
}

fn poll(s: &mut State, held: u32, anything: bool, raw_vks: &[u8]) -> bool {
    // Switching between Escape and B without releasing both is still one
    // Back action, but a different button must not prolong the closing press.
    let escape_pressed = held & BACK != 0 && s.menu.held & BACK == 0;
    let mut pressed = held & !s.menu.held & !BACK_SOURCES;
    if held & BACK_SOURCES != 0 && s.menu.held & BACK_SOURCES == 0 {
        pressed |= BACK;
    }
    s.menu.held = held;

    // F10 is reserved even while waiting for Enter/A to go up or capturing
    // a new binding. Neither a stuck key nor a simultaneous click can trap it.
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close_with(s, TOGGLE);
        } else {
            s.menu.open = true;
            s.menu.swallow = None;
            show(s);
        }
        return true;
    }

    // While listening for a rebind, capture the next keyboard key or Mouse1..Mouse5 click.
    if s.menu.open
        && let Some(rb) = &mut s.menu.rebind
    {
        // A fresh Escape cancels even on the exact poll that releases
        // Enter/A. Otherwise it becomes an ignored key and a later click
        // or keystroke can silently save a binding.
        if rb.wait_release && !escape_pressed {
            mnk::set_capturing_rebind(false);
            let _ = mnk::take_rebind_mouse_vk();
            if held & CONFIRM == 0 {
                rb.wait_release = false;
                rb.ignored.extend_from_slice(raw_vks);
                mnk::set_capturing_rebind(true);
            }
            return true;
        }
        let mouse = mnk::take_rebind_mouse_vk();
        let key_vk = if escape_pressed { Some(0x1b) } else { mouse.or_else(|| rb.next_key(raw_vks)) };
        if let Some(vk) = key_vk {
            mnk::set_capturing_rebind(false);
            let meta = mnk::CONTROLS[rb.control_idx];
            // The next poll uses rising edges against this poll's held mask.
            // The captured key cannot navigate or repeat until pressed again.
            s.menu.rebind = None;
            s.menu.repeat = None;
            if vk == 0x1B /* Esc */ {
                s.menu.note = Some("Rebind cancelled.".to_owned());
            } else if vk == 0x2E /* Delete */ {
                s.menu.note = Some(match mnk::set_binding(meta.key, None) {
                    Ok(path) => format!(
                        "Cleared {} (saved {}).",
                        meta.label,
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("bindings.ini")
                    ),
                    Err(e) => format!("Cleared {}, could not save ({e}).", meta.label),
                });
            } else {
                let name = mnk::vk_name(vk);
                s.menu.note = Some(match mnk::set_binding(meta.key, Some(vk)) {
                    Ok(path) => format!(
                        "Bound {} -> {name} ({}).",
                        meta.label,
                        path.file_name().and_then(|n| n.to_str()).unwrap_or("bindings.ini")
                    ),
                    Err(e) => format!("Could not bind {} -> {name} ({e}).", meta.label),
                });
            }
            show(s);
        }
        return true;
    }

    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if !s.menu.open {
        if let Some(hold) = &mut s.menu.swallow {
            hold.sources &= held;
            if hold.sources != 0 || (anything && Instant::now() < hold.deadline) {
                return true;
            }
            if anything {
                tracing::warn!(keyboard_keys = raw_vks.len(), actions = held,
                    "settings menu: input still held after closing, given back to the title");
            }
            s.menu.swallow = None;
        }
        return false;
    }
    let now = Instant::now();
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    } else if fov::mouse(s) {
        show(s);
    }
    true
}

fn close(s: &mut State) {
    close_with(s, BACK_SOURCES);
}

fn close_with(s: &mut State, sources: u32) {
    fov::cancel(s);
    s.menu.slider = None;
    mnk::set_capturing_rebind(false);
    s.menu.open = false;
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = Some(CloseHold {
        sources: s.menu.held & sources,
        deadline: Instant::now() + SWALLOW_MAX,
    });
    overlay::hide();
}

fn control_choice_count(row: ControlRow) -> usize {
    match row {
        ControlRow::AimSensitivity => AIM_SENS_STEPS.len(),
        ControlRow::StickSensitivity => STICK_SENS_STEPS.len(),
        ControlRow::InvertY
        | ControlRow::KeyboardDriving
        | ControlRow::NativeActions
        | ControlRow::AircraftBumperYaw
        | ControlRow::AutoPadLayout
        | ControlRow::WheelWeaponSwitch => 2,
        ControlRow::SprintMode => mnk::SprintMode::ALL.len(),
        ControlRow::VehicleAutoCenter => 3,
        ControlRow::PromptStyle => mnk::PromptMode::ALL.len(),
        ControlRow::Bind(_) | ControlRow::ResetDefaults => 0,
    }
}

fn control_current_idx(row: ControlRow) -> usize {
    match row {
        ControlRow::AimSensitivity => nearest_idx(AIM_SENS_STEPS, mnk::aim_sensitivity()),
        ControlRow::StickSensitivity => nearest_idx(STICK_SENS_STEPS, mnk::stick_sensitivity()),
        ControlRow::InvertY => usize::from(mnk::invert_y()),
        ControlRow::SprintMode => mnk::SprintMode::ALL
            .iter()
            .position(|&m| m == mnk::sprint_mode())
            .unwrap_or(0),
        ControlRow::KeyboardDriving => usize::from(mnk::keyboard_driving_setting()),
        ControlRow::VehicleAutoCenter => match mnk::vehicle_auto_center_mode() {
            AutoCenterMode::Off => 0,
            AutoCenterMode::Auto => 1,
            AutoCenterMode::On => 2,
        },
        ControlRow::NativeActions => usize::from(mnk::native_actions_enabled()),
        ControlRow::AircraftBumperYaw => usize::from(mnk::aircraft_bumper_yaw_enabled()),
        ControlRow::WheelWeaponSwitch => usize::from(mnk::wheel_weapon_switch_enabled()),
        ControlRow::AutoPadLayout => usize::from(mnk::auto_pad_layout_enabled()),
        ControlRow::PromptStyle => mnk::PromptMode::ALL
            .iter()
            .position(|&m| m == mnk::prompt_mode())
            .unwrap_or(0),
        ControlRow::Bind(_) | ControlRow::ResetDefaults => 0,
    }
}

fn control_choice_text(row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::AimSensitivity => {
            format!("{:.4}", AIM_SENS_STEPS[idx.min(AIM_SENS_STEPS.len() - 1)])
        }
        ControlRow::StickSensitivity => {
            format!("{:.3}", STICK_SENS_STEPS[idx.min(STICK_SENS_STEPS.len() - 1)])
        }
        ControlRow::InvertY
        | ControlRow::KeyboardDriving
        | ControlRow::NativeActions
        | ControlRow::AircraftBumperYaw
        | ControlRow::AutoPadLayout
        | ControlRow::WheelWeaponSwitch => {
            if idx != 0 { "on" } else { "off" }.to_owned()
        }
        ControlRow::SprintMode => mnk::SprintMode::ALL
            .get(idx)
            .copied()
            .unwrap_or_default()
            .as_str()
            .to_owned(),
        ControlRow::VehicleAutoCenter => match idx {
            0 => "off",
            1 => "auto (1.5s)",
            _ => "on",
        }
        .to_owned(),
        ControlRow::PromptStyle => mnk::PromptMode::ALL
            .get(idx)
            .copied()
            .unwrap_or_default()
            .as_str()
            .to_owned(),
        ControlRow::Bind(_) | ControlRow::ResetDefaults => String::new(),
    }
}

fn apply_control_choice(s: &mut State, row: ControlRow, idx: usize) {
    let file_label = |p: &std::path::Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bindings.ini")
            .to_owned()
    };
    let res = match row {
        ControlRow::AimSensitivity => {
            let v = AIM_SENS_STEPS[idx.min(AIM_SENS_STEPS.len() - 1)];
            mnk::set_aim_sensitivity(v).map(|p| format!("AimSensitivity -> {v:.4} ({})", file_label(&p)))
        }
        ControlRow::StickSensitivity => {
            let v = STICK_SENS_STEPS[idx.min(STICK_SENS_STEPS.len() - 1)];
            mnk::set_stick_sensitivity(v).map(|p| format!("Sensitivity -> {v:.3} ({})", file_label(&p)))
        }
        ControlRow::InvertY => {
            let on = idx != 0;
            mnk::set_invert_y(on).map(|p| {
                format!("InvertY -> {} ({})", if on { "on" } else { "off" }, file_label(&p))
            })
        }
        ControlRow::SprintMode => {
            let mode = mnk::SprintMode::ALL.get(idx).copied().unwrap_or_default();
            mnk::set_sprint_mode(mode)
                .map(|p| format!("SprintMode -> {} ({})", mode.as_str(), file_label(&p)))
        }
        ControlRow::KeyboardDriving => {
            let on = idx != 0;
            mnk::set_keyboard_driving(on).map(|p| {
                format!("KeyboardDriving -> {} ({})", if on { "on" } else { "off" }, file_label(&p))
            })
        }
        ControlRow::VehicleAutoCenter => {
            let mode = match idx {
                0 => AutoCenterMode::Off,
                1 => AutoCenterMode::Auto,
                _ => AutoCenterMode::On,
            };
            mnk::set_vehicle_auto_center_mode(mode)
                .map(|p| format!("VehicleAutoCenter -> {} ({})", mode.as_str(), file_label(&p)))
        }
        ControlRow::NativeActions => {
            let on = idx != 0;
            mnk::set_native_actions_enabled(on).map(|p| {
                format!("NativeActions -> {} ({})", if on { "on" } else { "off" }, file_label(&p))
            })
        }
        ControlRow::AircraftBumperYaw => {
            let on = idx != 0;
            mnk::set_aircraft_bumper_yaw_enabled(on).map(|p| {
                format!("AircraftBumperYaw -> {} ({})", if on { "on" } else { "off" }, file_label(&p))
            })
        }
        ControlRow::WheelWeaponSwitch => {
            let on = idx != 0;
            mnk::set_wheel_weapon_switch_enabled(on).map(|p| {
                format!(
                    "WheelWeaponSwitch -> {} ({})",
                    if on { "on" } else { "off" },
                    file_label(&p)
                )
            })
        }
        ControlRow::AutoPadLayout => {
            let on = idx != 0;
            mnk::set_auto_pad_layout(on).map(|p| {
                format!("AutoPadLayout -> {} ({})", if on { "on" } else { "off" }, file_label(&p))
            })
        }
        ControlRow::PromptStyle => {
            let mode = mnk::PromptMode::ALL.get(idx).copied().unwrap_or_default();
            mnk::set_prompt_mode(mode).map(|p| {
                format!("Prompts -> {} (next start, {})", mode.as_str(), file_label(&p))
            })
        }
        ControlRow::Bind(_) | ControlRow::ResetDefaults => return,
    };
    s.menu.note = Some(match res {
        Ok(msg) => msg,
        Err(e) => format!("Could not save bindings.ini ({e})."),
    });
}

fn act_on_controls(s: &mut State, act: u32) {
    let list = control_rows();
    let at = s.menu.cursor[CONTROLS_PAGE].min(list.len().saturating_sub(1));
    let Some(&row) = list.get(at) else { return };
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        let n = control_choice_count(row).max(1);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            apply_control_choice(s, row, e);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[CONTROLS_PAGE] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[CONTROLS_PAGE] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + pc - 1) % pc;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + 1) % pc;
    } else if act & CONFIRM != 0 {
        if !mnk::enabled() {
            s.menu.note = Some("Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax).".to_owned());
            return;
        }
        match row {
            ControlRow::Bind(i) => {
                s.menu.rebind = Some(Rebind { control_idx: i, wait_release: true, ignored: Vec::new() });
                return;
            }
            ControlRow::ResetDefaults => {
                s.menu.note = Some(match mnk::reset_defaults() {
                    Ok(p) => format!(
                        "Reset controls to defaults ({}).",
                        p.file_name().and_then(|n| n.to_str()).unwrap_or("bindings.ini")
                    ),
                    Err(e) => format!("Could not reset bindings.ini ({e})."),
                });
            }
            _ => s.menu.edit = Some(control_current_idx(row)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }

    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

fn act_on_world(s: &mut State, act: u32) {
    let Some(hooks) = super::world_menu() else {
        s.menu.page = 0;
        return;
    };
    let slot = Tab::World as usize;
    let at = s.menu.cursor[slot].min(WORLD_ROWS.len() - 1);
    let row = WORLD_ROWS[at];
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        let n = match row {
            WorldRow::Weather => WorldWeatherOverride::ALL.len(),
            WorldRow::Time => WorldTimeOverride::ALL.len(),
            WorldRow::FreezeTime | WorldRow::CleanHud | WorldRow::FreeCam => 2,
            WorldRow::FreeCamSpeed => WorldFreeCamSpeed::ALL.len(),
            WorldRow::FreeCamFov => WorldFreeCamFov::ALL.len(),
            WorldRow::LocationPreset => WorldLocationPreset::ALL.len(),
            WorldRow::TakeScreenshot
            | WorldRow::TeleportWaypoint
            | WorldRow::RepairVehicle
            | WorldRow::ClearWanted => 1,
        };
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            let msg = match row {
                WorldRow::Weather => (hooks.set_weather)(WorldWeatherOverride::from_index(e)),
                WorldRow::Time => (hooks.set_time)(WorldTimeOverride::from_index(e)),
                WorldRow::FreezeTime => (hooks.set_freeze_time)(e != 0),
                WorldRow::CleanHud => (hooks.set_clean_hud)(e != 0),
                WorldRow::FreeCam => (hooks.set_freecam)(e != 0),
                WorldRow::FreeCamSpeed => (hooks.set_freecam_speed)(WorldFreeCamSpeed::from_index(e)),
                WorldRow::FreeCamFov => (hooks.set_freecam_fov)(WorldFreeCamFov::from_index(e)),
                WorldRow::TakeScreenshot => (hooks.take_screenshot)(),
                WorldRow::LocationPreset => {
                    (hooks.teleport_location)(WorldLocationPreset::from_index(e))
                }
                WorldRow::TeleportWaypoint => (hooks.teleport_waypoint)(),
                WorldRow::RepairVehicle => (hooks.repair_vehicle)(),
                WorldRow::ClearWanted => (hooks.clear_wanted)(),
            };
            s.menu.note = Some(msg);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[slot] = (at + WORLD_ROWS.len() - 1) % WORLD_ROWS.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[slot] = (at + 1) % WORLD_ROWS.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + pc - 1) % pc;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + 1) % pc;
    } else if act & CONFIRM != 0 {
        let snap = (hooks.snapshot)();
        match row {
            WorldRow::Weather => s.menu.edit = Some(snap.weather as usize),
            WorldRow::Time => s.menu.edit = Some(snap.time as usize),
            WorldRow::FreezeTime => s.menu.edit = Some(usize::from(snap.freeze_time)),
            WorldRow::CleanHud => s.menu.edit = Some(usize::from(snap.clean_hud)),
            WorldRow::FreeCam => s.menu.edit = Some(usize::from(snap.freecam)),
            WorldRow::FreeCamSpeed => s.menu.edit = Some(snap.freecam_speed as usize),
            WorldRow::FreeCamFov => s.menu.edit = Some(snap.freecam_fov as usize),
            WorldRow::TakeScreenshot => s.menu.note = Some((hooks.take_screenshot)()),
            WorldRow::LocationPreset => s.menu.edit = Some(snap.location as usize),
            WorldRow::TeleportWaypoint => s.menu.note = Some((hooks.teleport_waypoint)()),
            WorldRow::RepairVehicle => s.menu.note = Some((hooks.repair_vehicle)()),
            WorldRow::ClearWanted => s.menu.note = Some((hooks.clear_wanted)()),
        }
    } else if act & BACK != 0 {
        close(s);
    }
}

fn act_on_coop(s: &mut State, act: u32) {
    let Some(hooks) = super::coop_menu() else {
        s.menu.page = 0;
        return;
    };
    let slot = Tab::Coop as usize;
    let at = s.menu.cursor[slot].min(COOP_ROWS.len() - 1);
    let row = COOP_ROWS[at];
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        if act & (UP | LEFT | DOWN | RIGHT) != 0 {
            s.menu.edit = Some(usize::from(e == 0));
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            let on = e != 0;
            let label = if on { "on" } else { "off" };
            match row {
                CoopRow::Hud => {
                    (hooks.set_hud)(on);
                    s.menu.note = Some(format!("Co-op HUD -> {label}."));
                }
                CoopRow::WorldSync => {
                    (hooks.set_world_sync)(on);
                    s.menu.note = Some(format!("Co-op World Sync -> {label}."));
                }
                CoopRow::TeleportToPeer => {}
            }
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[slot] = (at + COOP_ROWS.len() - 1) % COOP_ROWS.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[slot] = (at + 1) % COOP_ROWS.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + pc - 1) % pc;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (s.menu.page + 1) % pc;
    } else if act & CONFIRM != 0 {
        let snap = (hooks.snapshot)();
        match row {
            CoopRow::Hud => s.menu.edit = Some(usize::from(snap.hud_enabled)),
            CoopRow::WorldSync => s.menu.edit = Some(usize::from(snap.world_sync_enabled)),
            CoopRow::TeleportToPeer => {
                let msg = (hooks.teleport_to_peer)();
                s.menu.note = Some(msg);
            }
        }
    } else if act & BACK != 0 {
        close(s);
    }
}

fn change_perf_loc(s: &mut State, mode: LocationMode) {
    let want = if mode == LocationMode::Off { None } else { Some(mode) };
    if s.perf_loc_wanted == want && overlay::panel_loc() == mode {
        return;
    }
    let save_val = mode.as_str();
    if !s.path.as_os_str().is_empty()
        && let Err(e) = save_key(&s.path, &mut s.file, "perf_overlay_loc", Page::Picture, save_val)
    {
        s.menu.note = Some("Could not save settings.ini. Check file access and try again.".into());
        tracing::warn!(path = %s.path.display(), %e, "settings: perf_overlay_loc not saved");
        return;
    }
    s.perf_loc_wanted = want;
    overlay::ask_panel_loc(mode);
    println!("settings       menu: perf_overlay_loc -> {save_val}, at once, by the layer");
}

fn act_on(s: &mut State, act: u32) {
    let tabs = active_tabs();
    if s.menu.page >= tabs.len() {
        s.menu.page = 0;
    }
    let page = s.menu.page;
    let tab = tabs[page];
    if tab == Tab::Controls {
        act_on_controls(s, act);
        return;
    }
    if tab == Tab::World {
        act_on_world(s, act);
        return;
    }
    if tab == Tab::Coop {
        act_on_coop(s, act);
        return;
    }
    let list = setting_rows(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&item) = list.get(at) else { return };
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        match item {
            SettingRow::PerfOverlayLoc => {
                let n = LocationMode::ALL.len();
                if act & (UP | LEFT) != 0 {
                    s.menu.edit = Some((e + n - 1) % n);
                } else if act & (DOWN | RIGHT) != 0 {
                    s.menu.edit = Some((e + 1) % n);
                } else if act & CONFIRM != 0 {
                    s.menu.edit = None;
                    let mode = LocationMode::ALL.get(e).copied().unwrap_or(LocationMode::Off);
                    change_perf_loc(s, mode);
                } else if act & BACK != 0 {
                    s.menu.edit = None;
                }
                return;
            }
            SettingRow::Opt(o) => {
                let def = s.opts[o].def;
                if def.target == Target::FirstPersonFov {
                    fov::adjust(s, o, e, act);
                    return;
                }
                let n = super::pick_count(def) + 1;
                if act & (UP | LEFT) != 0 {
                    s.menu.edit = Some(step_choice(def, e, n - 1, n));
                } else if act & (DOWN | RIGHT) != 0 {
                    s.menu.edit = Some(step_choice(def, e, 1, n));
                } else if act & CONFIRM != 0 {
                    s.menu.edit = None;
                    if !hidden(def, e) {
                        change(s, o, pick(e));
                    }
                } else if act & BACK != 0 {
                    s.menu.edit = None;
                }
                return;
            }
        }
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (page + pc - 1) % pc;
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        let pc = page_count();
        s.menu.page = (page + 1) % pc;
    } else if act & CONFIRM != 0 {
        match item {
            SettingRow::PerfOverlayLoc => {
                if s.perf_loc_env.is_some() {
                    s.menu.note = Some(
                        "Fixed by LARP_PERF_OVERLAY_LOC in the environment: not changed here."
                            .to_owned(),
                    );
                } else {
                    let cur = s
                        .perf_loc_wanted
                        .unwrap_or_else(overlay::panel_loc);
                    s.menu.edit = Some(cur as usize);
                }
            }
            SettingRow::Opt(o) => match s.opts[o].env_name().filter(|_| s.opts[o].env.is_some()) {
                Some(var) => {
                    s.menu.note = Some(format!(
                        "Fixed by {var} in the environment: not changed here."
                    ))
                }
                None => {
                    let opt = &s.opts[o];
                    let current = index(opt.wanted);
                    // A saved Native or >77% scale may have come from a different profile.
                    // Open on the effective choice without overwriting the file.
                    s.menu.edit = Some(if hidden(opt.def, current) {
                        let fallback = if super::pick_value(opt.def, opt.wanted).is_some_and(|v| v < 0.98) {
                            "ultra quality"
                        } else {
                            "quality"
                        };
                        index(opt.def.choices.iter().position(|c| c.text == fallback))
                    } else {
                        current
                    });
                }
            },
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    let text = super::pick_save_text(def, to);
    if let Err(e) = save_choice(&s.path, &mut s.file, def, &text) {
        // The FOV slider previews before confirmation. All other choices
        // remain unapplied until the save succeeds, so retry stays possible.
        if def.target == Target::FirstPersonFov {
            super::ours(def.target, opt.written());
        }
        s.menu.note = Some("Could not save settings.ini. Check file access and try again.".into());
        tracing::warn!(path = %s.path.display(), %e, "settings: menu choice not saved");
        return;
    }
    opt.wanted = to;
    let saved = format!("written to {}", s.path.display());
    let when = match opt.when(s.live) {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, super::pick_value(def, to));
            if w == When::Now { "at once, by the layer" } else { "at the title's frame reset, which the layer asks for" }
                .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now { "at once" } else { "at once, by the title's frame reset" }.to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("one line at least");
        if !line.is_empty() && line.len() + 1 + word.len() > width {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span { column, text: text.into(), tone }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => ("now", Tone::Now),
        When::Reset => ("now, resets", Tone::Now),
        When::Start(_) => ("next start", Tone::Later),
    }
}

fn title_bar(active: Tab, tabs: &[Tab]) -> Row {
    let mut title = vec![span(1, "Settings", Tone::Heading)];
    let total_width: u16 = tabs.iter().map(|t| t.label().len() as u16 + 3).sum();
    let mut column = COLUMNS.saturating_sub(total_width).saturating_sub(1).max(11);
    for &tab in tabs {
        let name = tab.label();
        let tone = if tab == active { Tone::Value } else { Tone::Dim };
        let text = if tab == active {
            format!("[{name}]")
        } else {
            format!(" {name} ")
        };
        let width = text.len() as u16 + 1;
        title.push(span(column, text, tone));
        column += width;
    }
    row(Band::Title, title)
}

fn control_row_view(r: ControlRow) -> (&'static str, String, &'static str, &'static str) {
    match r {
        ControlRow::AimSensitivity => (
            "Aim sensitivity",
            format!("{:.4}", mnk::aim_sensitivity()),
            "now",
            "1:1 native mouse sensitivity (rad/count). Hotkeys: [ / ] adjust live.",
        ),
        ControlRow::StickSensitivity => (
            "Stick sensitivity",
            format!("{:.3}", mnk::stick_sensitivity()),
            "now",
            "Mouse-to-right-stick speed (used on weapon wheel and Alt RightStickMouse).",
        ),
        ControlRow::InvertY => (
            "Invert Y",
            if mnk::invert_y() { "on" } else { "off" }.to_owned(),
            "now",
            "Invert vertical 1:1 mouse aiming.",
        ),
        ControlRow::SprintMode => (
            "Sprint mode",
            mnk::sprint_mode().as_str().to_owned(),
            "now",
            "Optional Auto-Sprint mode: tap (auto-tap A), holda (hold A), click/hold (LS for Standard FPS).",
        ),
        ControlRow::KeyboardDriving => (
            "Keyboard driving",
            if mnk::keyboard_driving_setting() { "on" } else { "off" }.to_owned(),
            "now",
            "W/S gas/brake or throttle, Shift/Ctrl lean or pitch, Space handbrake/boat jump, Q/E yaw, G gear. F5 toggles.",
        ),
        ControlRow::VehicleAutoCenter => (
            "Vehicle auto-center",
            match mnk::vehicle_auto_center_mode() {
                AutoCenterMode::Off => "off",
                AutoCenterMode::Auto => "auto (1.5s)",
                AutoCenterMode::On => "on",
            }
            .to_owned(),
            if crate::vehicle::auto_center_hook_active() { "now" } else { "next start" },
            "Vehicle follow camera: auto (1.5s mouse hold), off (never), or on (stock). F8 cycles live.",
        ),
        ControlRow::NativeActions => (
            "Native PC actions",
            if mnk::native_actions_enabled() { "on" } else { "off" }.to_owned(),
            "now",
            "Direct PC native controls: wheel weapon switch, H headlights, G quick-throw, X shoulder, Ctrl dive, RMB car aim.",
        ),
        ControlRow::AircraftBumperYaw => (
            "Aircraft bumper yaw",
            if mnk::aircraft_bumper_yaw_enabled() { "on" } else { "off" }.to_owned(),
            "now",
            "Xbox-compatible pads: LB/RB yaw while piloting. Hold A first for normal bumper actions. Requires Native PC actions.",
        ),
        ControlRow::WheelWeaponSwitch => (
            "Wheel weapon switch",
            if mnk::wheel_weapon_switch_enabled() { "on" } else { "off" }.to_owned(),
            "now",
            "Scroll wheel cycles weapons on foot and items inside Weapon Wheel (Map zoom and Menus unaffected).",
        ),
        ControlRow::AutoPadLayout => (
            "Automatic controller layout",
            if mnk::auto_pad_layout_enabled() { "on" } else { "off" }.to_owned(),
            "now",
            "Adapt on-foot keys to the controller layout. Turn off to send the buttons you mapped.",
        ),
        ControlRow::PromptStyle => (
            "Button prompts",
            mnk::prompt_mode().as_str().to_owned(),
            "next start",
            "On-screen icon style: auto (PC key caps with bindings.ini), keys, xbox, or playstation.",
        ),
        ControlRow::Bind(i) => {
            let m = mnk::CONTROLS[i];
            (m.label, mnk::format_binding(m.key), "rebind", m.about)
        }
        ControlRow::ResetDefaults => (
            "Reset controls to defaults",
            "press Enter".to_owned(),
            "now",
            "Restore all default Mouse & Keyboard settings and bindings in bindings.ini.",
        ),
    }
}

fn show_controls(s: &State) {
    let list = control_rows();
    let at = s.menu.cursor[CONTROLS_PAGE].min(list.len().saturating_sub(1));
    let top = s.menu.top[CONTROLS_PAGE];
    let tabs = active_tabs();
    let mut rows = Vec::new();
    rows.push(title_bar(Tab::Controls, &tabs));
    rows.extend(world_row());
    rows.push(row(
        Band::Plain,
        vec![
            span(1, "Live Mouse & Keyboard (set in-game Controls preset to Classic).", Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let (label, value, when, _) = control_row_view(item);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let when_tone = match when {
            "next start" => Tone::Later,
            "rebind" => Tone::Dim,
            _ => Tone::Now,
        };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        if selected && s.menu.rebind.is_some() {
            spans.push(span(VALUE_AT, "[ Press key... ]", Tone::Later));
            spans.push(span(WHEN_AT, "listening", Tone::Later));
        } else if let Some(e) = s.menu.edit.filter(|_| selected) {
            spans.push(span(VALUE_AT, format!("< {} >", control_choice_text(item, e)), Tone::Value));
            spans.push(span(WHEN_AT, when, when_tone));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
            spans.push(span(WHEN_AT, when, when_tone));
        }
        rows.push(row(if selected { Band::Selected } else { Band::Plain }, spans));
    }

    rows.push(rule());
    let about_text = list.get(at).map_or("", |&item| control_row_view(item).3);
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let effect_text = if s.menu.rebind.is_some() {
        "Press any keyboard key or Mouse1..Mouse5 to bind. Esc cancels; Delete clears.".to_owned()
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        format!("Default: {}. Applies immediately and saves to bindings.ini.", mnk::CONTROLS[i].default_text)
    } else {
        "Applies immediately and saves to bindings.ini. Hotkeys: F5 on-foot, F6 cursor, F8 auto-center, [/] sens.".to_owned()
    };
    let mut effect = wrap(&effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(
            Band::Plain,
            vec![span(1, line, if s.menu.rebind.is_some() { Tone::Later } else { Tone::Now })],
        ));
    }

    let status = s.menu.note.clone().unwrap_or_else(|| match mnk::bindings_path() {
        Some(p) => format!("File: {}", p.display()),
        None => "Inactive: Mouse & Keyboard disabled (LARP_MNK=0, Enabled=0, or invalid bindings.ini).".to_owned(),
    });
    let max_status = (COLUMNS - 2) as usize;
    let status = if status.chars().count() > max_status {
        let tail: String = status
            .chars()
            .rev()
            .take(max_status - 3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("...{tail}")
    } else {
        status
    };
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.rebind.is_some() {
        "Press key or Mouse1-5   Esc cancel   Delete clear"
    } else if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move  Left/Right tab  Enter edit/rebind  Esc close  F10 hide"
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel { columns: COLUMNS, rows });
}

/// The current weather and season, when something reports them
/// ([`super::set_world_line`]): a row per line (at most two), each cut to the
/// panel's width.
fn world_row() -> Vec<Row> {
    let text = super::world_line();
    let max = (COLUMNS - 2) as usize;
    text.lines()
        .filter(|line| !line.is_empty())
        .take(2)
        .map(|line| {
            let line: String = line.chars().take(max).collect();
            row(Band::Plain, vec![span(1, line, Tone::Value)])
        })
        .collect()
}

fn world_row_view(r: WorldRow, snap: &super::WorldMenuSnapshot) -> (&'static str, &'static str, &'static str, &'static str) {
    let vm_when = if snap.script_vm_ready { "now" } else { "1.0.2.1" };
    match r {
        WorldRow::Weather => (
            "Weather override",
            snap.weather.label(),
            vm_when,
            "Override live weather on the script thread (Auto returns control to the game).",
        ),
        WorldRow::Time => (
            "Time of day",
            snap.time.label(),
            vm_when,
            "Jump and hold in-game clock time (Auto returns normal time progression).",
        ),
        WorldRow::FreezeTime => (
            "Freeze time",
            if snap.freeze_time { "On" } else { "Off" },
            vm_when,
            "Pause or resume the in-game world clock for Golden Hour or Night photography.",
        ),
        WorldRow::CleanHud => (
            "Clean HUD (F11)",
            if snap.clean_hud { "On" } else { "Off" },
            "now",
            "Hide HUD and radar during gameplay for clean screenshots (Pause/Map auto-show). F11 toggles.",
        ),
        WorldRow::FreeCam => (
            "Free-Cam",
            if snap.freecam { "On" } else { "Off" },
            vm_when,
            "6-DoF Photo-Studio camera: WASD move, Space/Ctrl up/down, Arrows/mouse look, Q/E roll, R reset.",
        ),
        WorldRow::FreeCamSpeed => (
            "Free-Cam speed",
            snap.freecam_speed.label(),
            vm_when,
            "Base Free-Cam movement speed (hold Shift for 3x fast, Alt for 0.25x slow).",
        ),
        WorldRow::FreeCamFov => (
            "Free-Cam FOV",
            snap.freecam_fov.label(),
            vm_when,
            "Vertical field of view (degrees) for Free-Cam framing (35 telephoto to 95 wide).",
        ),
        WorldRow::TakeScreenshot => (
            "Take screenshot (F12)",
            "press Enter",
            "now",
            "Save a lossless full-resolution PNG to Photos without F9/F10 overlays (auto district tag).",
        ),
        WorldRow::TeleportWaypoint => (
            "Teleport to waypoint",
            "press Enter",
            vm_when,
            "Teleport to your active pause-map waypoint (brings your current vehicle along).",
        ),
        WorldRow::LocationPreset => (
            "Location preset",
            snap.location.label(),
            vm_when,
            "Choose one of 8 verified Leonida spots (Left/Right) and press Enter to teleport.",
        ),
        WorldRow::RepairVehicle => (
            "Repair & clean vehicle",
            "press Enter",
            vm_when,
            "Fully repair damage, engine health, and wash dirt off your current vehicle.",
        ),
        WorldRow::ClearWanted => (
            "Clear wanted level",
            "press Enter",
            vm_when,
            "Immediately clear your active police wanted level (Singleplayer & Co-op).",
        ),
    }
}

fn world_row_effect(row: WorldRow, script_vm_ready: bool) -> (&'static str, Tone) {
    match row {
        WorldRow::CleanHud => (
            "Takes effect immediately. Press F11 anytime in-game to toggle with a 1.5s toast.",
            Tone::Now,
        ),
        WorldRow::TakeScreenshot => (
            "Saves atomically to Photos with live district tag; F11 + F12 gives a 100% spotless shot.",
            Tone::Now,
        ),
        _ if !script_vm_ready => (
            "Requires retail GTA VI 1.0.2.1 script VM; Clean HUD & F12 screenshots work on every build.",
            Tone::Later,
        ),
        WorldRow::Weather => (
            "Purely user-triggered live override in Singleplayer & Co-op (zero idle overhead).",
            Tone::Now,
        ),
        WorldRow::Time => (
            "Applies via SET_CLOCK_TIME; pairs cleanly with Freeze time and F11 Clean HUD.",
            Tone::Now,
        ),
        WorldRow::FreezeTime => (
            "Uses retail 1.0.2.1 PAUSE_CLOCK; purely user-triggered with zero overhead when Off.",
            Tone::Now,
        ),
        WorldRow::FreeCam => (
            "Freezes player ped while flying; toggles Off cleanly and destroys script camera on exit.",
            Tone::Now,
        ),
        WorldRow::FreeCamSpeed => (
            "Applies live while Free-Cam is active; zero runtime overhead when Free-Cam is Off.",
            Tone::Now,
        ),
        WorldRow::FreeCamFov => (
            "Applies live via verified retail 1.0.2.1 SET_CAM_FOV (vertical degrees).",
            Tone::Now,
        ),
        WorldRow::TeleportWaypoint => (
            "Purely user-triggered: streams destination collision safely before landing.",
            Tone::Now,
        ),
        WorldRow::LocationPreset => (
            "Purely user-triggered: brings your vehicle along and probes safe ground height.",
            Tone::Now,
        ),
        WorldRow::RepairVehicle => (
            "Purely user-triggered one-shot repair and wash; zero runtime cost when idle.",
            Tone::Now,
        ),
        WorldRow::ClearWanted => (
            "Purely user-triggered one-shot action via CLEAR_PLAYER_WANTED_LEVEL.",
            Tone::Now,
        ),
    }
}

fn show_world(s: &State) {
    let Some(hooks) = super::world_menu() else {
        return;
    };
    let snap = (hooks.snapshot)();
    let slot = Tab::World as usize;
    let at = s.menu.cursor[slot].min(WORLD_ROWS.len() - 1);
    let tabs = active_tabs();
    let mut rows = Vec::new();
    rows.push(title_bar(Tab::World, &tabs));
    rows.extend(world_row());
    let header_max = usize::from(WHEN_AT.saturating_sub(2));
    let status_header: String = snap.status_line.chars().take(header_max).collect();
    rows.push(row(
        Band::Plain,
        vec![
            span(1, status_header, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, WORLD_ROWS.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot_row in 0..VISIBLE {
        let Some(&item) = WORLD_ROWS.get(slot_row) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = slot_row == at;
        let (label, value, when, _) = world_row_view(item, &snap);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let when_tone = if when == "now" { Tone::Now } else { Tone::Later };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        if let Some(e) = s.menu.edit.filter(|_| selected) {
            let txt = match item {
                WorldRow::Weather => WorldWeatherOverride::from_index(e).label(),
                WorldRow::Time => WorldTimeOverride::from_index(e).label(),
                WorldRow::FreezeTime | WorldRow::CleanHud | WorldRow::FreeCam => {
                    if e != 0 { "On" } else { "Off" }
                }
                WorldRow::FreeCamSpeed => WorldFreeCamSpeed::from_index(e).label(),
                WorldRow::FreeCamFov => WorldFreeCamFov::from_index(e).label(),
                WorldRow::LocationPreset => WorldLocationPreset::from_index(e).label(),
                WorldRow::TakeScreenshot
                | WorldRow::TeleportWaypoint
                | WorldRow::RepairVehicle
                | WorldRow::ClearWanted => value,
            };
            spans.push(span(VALUE_AT, format!("< {txt} >"), Tone::Value));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
        }
        spans.push(span(WHEN_AT, when, when_tone));
        rows.push(row(if selected { Band::Selected } else { Band::Plain }, spans));
    }

    rows.push(rule());
    let active_row = WORLD_ROWS[at];
    let about_text = world_row_view(active_row, &snap).3;
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let (effect_text, effect_tone) = world_row_effect(active_row, snap.script_vm_ready);
    let mut effect = wrap(effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }

    let status = s.menu.note.clone().unwrap_or_else(|| {
        format!(
            "Weather: {} | Time: {} | Cam: {} | HUD: {}",
            snap.weather.label(),
            snap.time.label(),
            if snap.freecam { "Free" } else { "Game" },
            if snap.clean_hud { "Clean" } else { "Normal" }
        )
    });
    let status: String = status.chars().take((COLUMNS - 2) as usize).collect();
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        if active_row == WorldRow::LocationPreset {
            "Left/Right choose spot   A/Enter teleport   B/Esc cancel"
        } else {
            "Left/Right choose   A/Enter set   B/Esc cancel"
        }
    } else {
        "Up/Down move  Left/Right tab  Enter change/run  Esc close  F10 hide"
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel { columns: COLUMNS, rows });
}

fn coop_row_view(r: CoopRow, snap: &super::CoopMenuSnapshot) -> (&'static str, &'static str, &'static str, &'static str) {
    match r {
        CoopRow::Hud => (
            "Co-op HUD",
            if snap.hud_enabled { "on" } else { "off" },
            "now",
            "Show or hide the live top-right Co-op session HUD overlay.",
        ),
        CoopRow::WorldSync => (
            "Co-op World Sync",
            if snap.world_sync_enabled { "on" } else { "off" },
            "now",
            "Synchronize host in-game clock and weather across connected Co-op players.",
        ),
        CoopRow::TeleportToPeer => (
            "Teleport to Peer",
            "press Enter",
            "now",
            "Queue a safe one-shot teleport beside the closest connected peer (+2.5m offset).",
        ),
    }
}

fn show_coop(s: &State) {
    let Some(hooks) = super::coop_menu() else {
        return;
    };
    let snap = (hooks.snapshot)();
    let slot = Tab::Coop as usize;
    let at = s.menu.cursor[slot].min(COOP_ROWS.len() - 1);
    let tabs = active_tabs();
    let mut rows = Vec::new();
    rows.push(title_bar(Tab::Coop, &tabs));
    rows.extend(world_row());
    let header_max = usize::from(WHEN_AT.saturating_sub(2));
    let status_header: String = snap.status_line.chars().take(header_max).collect();
    rows.push(row(
        Band::Plain,
        vec![
            span(1, status_header, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, COOP_ROWS.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = COOP_ROWS.get(slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = slot == at;
        let (label, value, when, _) = coop_row_view(item, &snap);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        if let Some(e) = s.menu.edit.filter(|_| selected) {
            let txt = if e != 0 { "on" } else { "off" };
            spans.push(span(VALUE_AT, format!("< {txt} >"), Tone::Value));
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
        }
        spans.push(span(WHEN_AT, when, Tone::Now));
        rows.push(row(if selected { Band::Selected } else { Band::Plain }, spans));
    }

    rows.push(rule());
    let about_text = coop_row_view(COOP_ROWS[at], &snap).3;
    let mut about = wrap(about_text, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }

    let effect_text = match COOP_ROWS[at] {
        CoopRow::Hud => "Applies immediately without restarting the game.",
        CoopRow::WorldSync => "Applies immediately to host clock/weather broadcast and client sync.",
        CoopRow::TeleportToPeer => "Runs safely on the elected script thread using SET_ENTITY_COORDS_NO_OFFSET.",
    };
    let mut effect = wrap(effect_text, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Now)]));
    }

    let status = s.menu.note.clone().unwrap_or_else(|| match &snap.closest_peer_label {
        Some(peer) => format!("Peers: {} | Closest: {peer}", snap.peer_count),
        None => format!("Peers: {} | Waiting for a remote peer with live coordinates.", snap.peer_count),
    });
    let status: String = status.chars().take((COLUMNS - 2) as usize).collect();
    rows.push(row(Band::Plain, vec![span(1, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move  Left/Right tab  Enter toggle/run  Esc close  F10 hide"
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel { columns: COLUMNS, rows });
}

/// Redraws the F10 panel immediately if it is currently open (e.g. after F11 Clean HUD toggle).
pub(super) fn refresh_if_open(s: &mut State) {
    if s.menu.open {
        show(s);
    }
}

/// The panel for the menu as it stands, shown from the next present.
fn show(s: &mut State) {
    let tabs = active_tabs();
    if s.menu.page >= tabs.len() {
        s.menu.page = 0;
    }
    let page = s.menu.page;
    let tab = tabs[page];
    let mut previous = s.menu.slider.take();
    if tab == Tab::Controls {
        show_controls(s);
        return;
    }
    if tab == Tab::World {
        show_world(s);
        return;
    }
    if tab == Tab::Coop {
        show_coop(s);
        return;
    }
    let list = setting_rows(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.push(title_bar(tab, &tabs));
    rows.extend(world_row());
    let about_page = match PAGES[page] {
        Page::Picture => "Read in the title's code.",
        Page::Untested => "Read by the title; their effect on this host is not known.",
    };
    rows.push(row(
        Band::Plain,
        vec![
            span(1, about_page, Tone::Dim),
            span(WHEN_AT + 6, format!("{}/{}", at + 1, list.len()), Tone::Dim),
        ],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        match item {
            SettingRow::PerfOverlayLoc => {
                let label_tone = if selected { Tone::Heading } else { Tone::Text };
                let mut spans = vec![span(LABEL_AT, "F9 location", label_tone)];
                match (&s.perf_loc_env, s.menu.edit.filter(|_| selected)) {
                    (Some((text, _)), _) => {
                        spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                        spans.push(span(WHEN_AT, "environment", Tone::Fixed));
                    }
                    (None, Some(e)) => {
                        let mode = LocationMode::ALL.get(e).copied().unwrap_or(LocationMode::Off);
                        spans.push(span(VALUE_AT, format!("< {} >", mode.as_str()), Tone::Value));
                        spans.push(span(WHEN_AT, "now", Tone::Now));
                    }
                    (None, None) => {
                        let mode = s.perf_loc_wanted.unwrap_or_else(overlay::panel_loc);
                        spans.push(span(VALUE_AT, mode.as_str(), Tone::Value));
                        spans.push(span(WHEN_AT, "now", Tone::Now));
                    }
                }
                rows.push(row(if selected { Band::Selected } else { Band::Plain }, spans));
            }
            SettingRow::Opt(o) => {
                let opt = &s.opts[o];
                if opt.def.target == Target::FirstPersonFov {
                    let edit = s.menu.edit.filter(|_| selected);
                    rows.push(fov::row(opt, selected, edit));
                    if selected || s.menu.edit.is_none() {
                        s.menu.slider = Some(previous.take().unwrap_or_else(|| fov::Slider::new(top + slot, o)));
                    }
                    continue;
                }
                let label_tone = if selected { Tone::Heading } else { Tone::Text };
                let mut spans = vec![span(LABEL_AT, opt.def.label, label_tone)];
                match (&opt.env, s.menu.edit.filter(|_| selected)) {
                    (Some((text, _)), _) => {
                        spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                        spans.push(span(WHEN_AT, "environment", Tone::Fixed));
                    }
                    (None, Some(e)) => {
                        spans.push(span(
                            VALUE_AT,
                            format!("< {} >", opt.text(pick(e))),
                            Tone::Value,
                        ));
                        let (w, t) = when_text(opt.when(s.live));
                        spans.push(span(WHEN_AT, w, t));
                    }
                    (None, None) => {
                        spans.push(span(VALUE_AT, opt.text(opt.wanted), Tone::Value));
                        let (w, t) = when_text(opt.when(s.live));
                        spans.push(span(WHEN_AT, w, t));
                    }
                }
                rows.push(row(
                    if selected {
                        Band::Selected
                    } else {
                        Band::Plain
                    },
                    spans,
                ));
            }
        }
    }
    rows.push(rule());
    let selected_item = list.get(at).copied();
    let selected = match selected_item {
        Some(SettingRow::Opt(o)) => Some(&s.opts[o]),
        _ => None,
    };
    let about_raw = match selected_item {
        Some(SettingRow::PerfOverlayLoc) => {
            "Show live district or coordinates in the F9 performance overlay (off, district, coords)."
        }
        Some(SettingRow::Opt(o)) => s.opts[o].def.about,
        None => "",
    };
    let mut about = wrap(about_raw, (COLUMNS - 2) as usize);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected_item {
        Some(SettingRow::PerfOverlayLoc) => match &s.perf_loc_env {
            Some((text, _)) => (
                format!("Fixed by LARP_PERF_OVERLAY_LOC={text} in the environment; the file's value is not used."),
                Tone::Fixed,
                String::new(),
            ),
            None => (
                "Takes effect at once. Zero shader cache impact.".to_owned(),
                Tone::Now,
                String::new(),
            ),
        },
        Some(SettingRow::Opt(o)) => {
            let o = &s.opts[o];
            match (&o.env, o.env_name()) {
                (Some((text, _)), Some(var)) => (
                    format!("Fixed by {var}={text} in the environment; the file's value is not used."),
                    Tone::Fixed,
                    if matches!(o.def.target, Target::UpscalerScale | Target::DisplaySync) {
                        super::ours_status(o.def.target)
                    } else {
                        String::new()
                    },
                ),
                _ => {
                    let when = o.when(s.live);
                    let tone = if matches!(when, When::Now | When::Reset) {
                        Tone::Now
                    } else {
                        Tone::Later
                    };
                    let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                        format!("This run: {}.", o.text(o.running))
                    } else {
                        super::ours_status(o.def.target)
                    };
                    (file::when(when), tone, running)
                }
            }
        }
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, (COLUMNS - 2) as usize);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(1, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(1, line, Tone::Later)]));
    if s.menu.note.is_none() && s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                "No hooks for this build: the title's settings are not changed.",
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() && selected.is_some_and(|o| o.def.target == Target::FirstPersonFov) {
        "Left/Right adjust   Down reset   A/Enter save   B/Esc cancel"
    } else if s.menu.edit.is_some() {
        "Left/Right choose   A/Enter set   B/Esc cancel"
    } else {
        "Up/Down move   Left/Right page   A/Enter change   B/Esc close   F10 hide"
    };
    rows.push(row(Band::Plain, vec![span(1, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_menu() -> State {
        State {
            path: Default::default(),
            file: file::File::parse(""),
            opts: Vec::new(),
            perf_loc_wanted: None,
            perf_loc_env: None,
            menu: Menu { open: true, ..Menu::default() },
            manager: None,
            live: false,
            applied: false,
        }
    }

    #[test]
    fn automatic_pad_layout_is_one_switch_outside_the_action_list() {
        let rows = control_rows();
        assert_eq!(rows.iter().filter(|r| matches!(r, ControlRow::AutoPadLayout)).count(), 1);
        assert_eq!(control_choice_count(ControlRow::AutoPadLayout), 2);
        assert_eq!(control_choice_text(ControlRow::AutoPadLayout, 0), "off");
        assert_eq!(control_choice_text(ControlRow::AutoPadLayout, 1), "on");
        assert!(!mnk::CONTROLS.iter().any(|m| m.key == "AutoPadLayout"));
    }

    #[test]
    fn close_waits_for_the_original_press_even_past_the_deadline() {
        for (action, keys) in [(TOGGLE, &[0x79][..]), (BACK, &[0x1b][..]), (PAD_BACK, &[][..])] {
            let mut s = open_menu();
            // Controls accepts Back without a settings file or picture rows.
            s.menu.page = CONTROLS_PAGE;
            assert!(poll(&mut s, action, true, keys));
            assert!(!s.menu.open);
            assert!(poll(&mut s, action, true, keys));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(poll(&mut s, action, true, keys));
            assert!(!poll(&mut s, 0, false, &[]));
            assert!(!poll(&mut s, BACK, true, &[0x1b]));
        }
    }

    #[test]
    fn closing_back_follows_only_continuous_visible_connections() {
        use crate::modules::gameinput::back_sample;
        let sample = |reports: &[(u64, bool)]| back_sample(true, Some((1, true)), true, reports);
        let hid = sample(&[(8, true)]);
        let replaced = sample(&[(7, true), (8, false)]);
        let disconnected = sample(&[(7, true)]);
        let overlap = back_sample(false, Some((1, true)), false, &[(8, true)]);
        let host = back_sample(false, Some((1, true)), false, &[]);
        let script = back_sample(false, None, true, &[]);
        let script_on_idle_pad = back_sample(false, Some((1, false)), true, &[]);
        assert_eq!(script_on_idle_pad.held, SCRIPT_BACK);
        let both = back_sample(false, Some((1, true)), true, &[]);
        assert_eq!(hid.held, PAD_BACK << 4);
        assert_eq!(sample(&[(7, false), (8, true)]).held, 0);
        assert_eq!(both.held, PAD_BACK | SCRIPT_BACK);
        assert_eq!(overlap.held, PAD_BACK | (PAD_BACK << 4));
        let read = |s: &mut State, b: BackPads| poll_with_pad_ids(s, b.held, b.held != 0, &[], b.ids);
        for (first, next, last, taken) in [
            (hid, hid, hid, true),
            (hid, replaced, replaced, false),
            (hid, replaced, hid, false),
            (hid, disconnected, disconnected, false),
            (overlap, host, host, true),
            (overlap, hid, hid, true),
            (host, both, script, false),
            (script, both, host, false),
            (script_on_idle_pad, both, host, false),
            (both, script, script, true),
            (host, host, back_sample(false, Some((2, true)), false, &[]), false),
            (both, hid, hid, false),
        ] {
            let mut s = open_menu();
            s.menu.page = CONTROLS_PAGE;
            assert!(read(&mut s, first));
            assert!(!s.menu.open);
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now() + Duration::from_secs(3600);
            assert!(read(&mut s, next));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert_eq!(read(&mut s, last), taken, "{first:?} -> {next:?} -> {last:?}");
        }
    }

    fn poll_back(s: &mut State, sources: u32) -> bool {
        let keys: &[u8] = if sources & BACK != 0 { &[0x1b] } else { &[] };
        poll(s, sources, sources != 0, keys)
    }

    #[test]
    fn back_handoff_without_a_neutral_poll_keeps_only_the_grace_period() {
        for (first, second) in [(BACK, PAD_BACK), (PAD_BACK, BACK), (PAD_BACK, PAD_BACK << 1)] {
            let mut s = open_menu();
            s.menu.page = CONTROLS_PAGE;
            assert!(poll_back(&mut s, first));
            assert!(!s.menu.open);
            assert!(poll_back(&mut s, second));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(!poll_back(&mut s, second));
            assert!(s.menu.swallow.is_none());
        }
    }

    #[test]
    fn back_handoff_during_overlap_waits_only_for_continuous_closing_presses() {
        for (first, second) in [(BACK, PAD_BACK), (PAD_BACK, BACK), (PAD_BACK << 4, PAD_BACK << 1)] {
            let mut s = open_menu();
            s.menu.page = CONTROLS_PAGE;
            assert!(poll_back(&mut s, first));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(poll_back(&mut s, first | second));
            assert!(!poll_back(&mut s, second));

            // Both closed together. Once released, the first button cannot
            // take over again when the second is finally released.
            let mut s = open_menu();
            s.menu.page = CONTROLS_PAGE;
            assert!(poll_back(&mut s, first | second));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(poll_back(&mut s, second));
            assert!(poll_back(&mut s, first | second));
            assert!(!poll_back(&mut s, first));
        }
    }

    #[test]
    fn back_handoff_does_not_turn_edit_cancel_into_a_second_navigation_press() {
        let mut s = open_menu();
        // Redraw an in-memory settings row without loading live bindings.
        s.opts = crate::settings::options(&s.path, &s.file);
        s.opts.retain(|o| o.def.key == "reflection_quality");
        s.menu.page = 1;
        s.menu.edit = Some(0);
        assert!(poll_back(&mut s, PAD_BACK));
        assert!(s.menu.open && s.menu.edit.is_none());
        let mut ids = [0; BACK_PADS];
        ids[0] = 7;
        assert!(poll_with_pad_ids(&mut s, PAD_BACK, true, &[], ids));
        assert!(s.menu.open);
        assert!(poll_back(&mut s, PAD_BACK | BACK));
        assert!(poll_back(&mut s, BACK));
        assert!(s.menu.open);
        assert!(poll_back(&mut s, 0));
        assert!(poll_back(&mut s, BACK));
        assert!(!s.menu.open);
    }

    #[test]
    fn a_neutral_poll_releases_immediately_but_drift_and_unrelated_holds_are_bounded() {
        let mut s = open_menu();
        assert!(poll(&mut s, TOGGLE, true, &[0x79]));
        assert!(!poll(&mut s, 0, false, &[]));
        assert!(!poll(&mut s, 0, true, b"W"));

        // A trigger or mild drift contributes only to "anything". Larger
        // left-stick drift also contributes a menu direction.
        for (held, keys) in [(0, &[][..]), (UP, &[][..]), (0, &b"W"[..]), (BACK, &[0x1b][..])] {
            let mut s = open_menu();
            assert!(poll(&mut s, TOGGLE | held, true, &[0x79]));
            assert!(poll(&mut s, held, true, keys));
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(!poll(&mut s, held, true, keys));
            assert!(s.menu.swallow.is_none());
            assert!(!poll(&mut s, held, true, keys));
        }
    }

    #[test]
    fn reopening_cancels_the_previous_hold_and_a_new_back_press_is_not_the_old_one() {
        let mut s = open_menu();
        assert!(poll(&mut s, TOGGLE, true, &[0x79]));
        assert!(poll(&mut s, 0, true, &[]));
        assert!(poll(&mut s, TOGGLE, true, &[0x79]));
        assert!(s.menu.open && s.menu.swallow.is_none());
        assert!(poll(&mut s, 0, false, &[]));
        s.menu.page = CONTROLS_PAGE;
        assert!(poll(&mut s, PAD_BACK, true, &[]));
        assert!(poll(&mut s, 0, true, &[]));
        s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
        assert!(!poll(&mut s, PAD_BACK, true, &[]));
    }

    #[test]
    fn escape_cancels_even_when_confirm_releases_in_the_same_poll() {
        for confirm in [0, CONFIRM] {
            let mut s = open_menu();
            s.menu.rebind = Some(Rebind { control_idx: 0, wait_release: true, ignored: Vec::new() });
            assert!(poll(&mut s, CONFIRM, true, &[0x0d]));
            assert!(poll(&mut s, confirm | BACK, true, &[0x1b]));
            assert!(s.menu.open && s.menu.rebind.is_none());
            assert_eq!(s.menu.note.as_deref(), Some("Rebind cancelled."));
            assert!(poll(&mut s, BACK, true, &[0x1b, b'K']));
            assert!(s.menu.open && s.menu.rebind.is_none());
        }
    }

    #[test]
    fn escape_beats_a_fresh_key_and_click_on_release_or_during_rebind() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN;

        // The bindings store and mouse queue are process-wide. An empty file
        // loads built-in defaults. Block the atomic writer even on regression.
        const CHILD: &str = "LARP_TEST_REBIND_ESCAPE";
        let Some(root) = std::env::var_os(CHILD) else {
            let root = std::env::temp_dir().join(format!("larp-rebind-{}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let path = root.join("bindings.ini");
            std::fs::File::create_new(&path).unwrap();
            let blocker = path.with_extension("ini.new");
            std::fs::create_dir(&blocker).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, &root)
                .env("LARP_MNK", "1")
                .env("LARP_MNK_BINDINGS", &path)
                .env("LARP_DATA_DIR", &path)
                .output();
            std::fs::remove_dir(blocker).unwrap();
            std::fs::remove_file(path).unwrap();
            std::fs::remove_dir(root).unwrap();
            let output = output.unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed;"),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        };
        let root = std::path::PathBuf::from(root);
        let path = root.join("bindings.ini");
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(std::env::var_os("LARP_MNK_BINDINGS").as_deref(), Some(path.as_os_str()));
        assert!(path.is_file() && path.with_extension("ini.new").is_dir());
        assert_eq!(mnk::bindings_path(), Some(path));

        for (capturing, click) in [(false, false), (true, false), (true, true)] {
            let mut s = open_menu();
            s.menu.page = CONTROLS_PAGE;
            s.menu.cursor[CONTROLS_PAGE] = control_rows()
                .iter()
                .position(|r| matches!(r, ControlRow::Bind(0)))
                .unwrap();
            assert!(poll(&mut s, CONFIRM, true, &[0x0d, b'W']));
            assert!(s.menu.rebind.as_ref().unwrap().wait_release);
            if capturing {
                assert!(poll(&mut s, 0, true, b"W"));
                assert!(!s.menu.rebind.as_ref().unwrap().wait_release);
            }
            if click {
                assert_eq!(mnk::window_message(std::ptr::null_mut(), WM_LBUTTONDOWN, 0, 0), Some(0));
            }
            // K precedes Escape so ordinary first-key selection would try to save.
            assert!(poll(&mut s, BACK, true, &[b'W', b'K', 0x1b]));
            assert!(s.menu.open && s.menu.rebind.is_none());
            // A save attempt, including a failed one, reports a different note.
            assert_eq!(s.menu.note.as_deref(), Some("Rebind cancelled."));
            assert_eq!(mnk::take_rebind_mouse_vk(), None);
            assert!(poll(&mut s, BACK, true, &[b'W', b'K', 0x1b]));
            assert!(s.menu.open);

            // Start another edit without releasing W or K. Neither key nor
            // the cancelled click may complete it, even after both keys lift.
            assert!(poll(&mut s, CONFIRM, true, &[0x0d, b'W', b'K']));
            assert!(poll(&mut s, 0, true, b"WK"));
            assert!(poll(&mut s, 0, true, b"WK"));
            assert!(poll(&mut s, 0, false, &[]));
            let rb = s.menu.rebind.as_mut().unwrap();
            assert!(!rb.wait_release);
            assert_eq!(rb.next_key(b"K"), Some(b'K'));
            assert!(poll(&mut s, BACK, true, &[0x1b]));
            assert_eq!(s.menu.note.as_deref(), Some("Rebind cancelled."));
        }
    }

    #[test]
    fn rebind_ignores_preexisting_keys_and_f10_can_always_close() {
        let mut s = open_menu();
        s.menu.rebind = Some(Rebind { control_idx: 0, wait_release: true, ignored: Vec::new() });
        assert!(poll(&mut s, CONFIRM, true, &[0x0d, b'W']));
        assert!(poll(&mut s, 0, true, b"W"));
        let rb = s.menu.rebind.as_mut().unwrap();
        assert!(!rb.wait_release);
        assert_eq!(rb.next_key(b"W"), None);
        assert_eq!(rb.next_key(&[b'W', 0x10, b'K']), Some(b'K'));
        assert_eq!(rb.next_key(&[]), None);
        assert_eq!(rb.next_key(b"W"), Some(b'W'));
        // Escape cancels the rebind. A held Escape must not close the menu too.
        assert!(poll(&mut s, BACK, true, &[0x1b]));
        assert!(s.menu.open && s.menu.rebind.is_none());
        assert!(poll(&mut s, BACK, true, &[0x1b]));
        assert!(s.menu.open);
        assert!(poll(&mut s, BACK | TOGGLE, true, &[0x1b, 0x79]));
        assert!(!s.menu.open);
        for wait_release in [false, true] {
            let mut s = open_menu();
            s.menu.rebind = Some(Rebind { control_idx: 0, wait_release, ignored: Vec::new() });
            assert!(poll(&mut s, CONFIRM | TOGGLE, true, &[0x0d, 0x79]));
            assert!(!s.menu.open && s.menu.rebind.is_none());
            s.menu.swallow.as_mut().unwrap().deadline = Instant::now();
            assert!(poll(&mut s, TOGGLE, true, &[0x79]));
            assert!(!poll(&mut s, CONFIRM, true, &[0x0d]));
        }
    }

    #[test]
    fn reflection_quality_waits_for_restart_in_both_directions() {
        use crate::settings::{BLOCK_SIZE, applying, load};
        use std::sync::atomic::Ordering;

        // load and applying touch process-wide settings shared with other tests.
        const CHILD: &str = "LARP_TEST_REFLECTION_RESTART";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed;"),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let root = std::env::temp_dir().join(format!("larp-reflections-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.ini");
        std::fs::write(&path, "[untested]\nreflection_quality = default\n").unwrap();
        let apply = |title: i32| {
            let mut block = [0u8; BLOCK_SIZE];
            block[0x4c4..0x4c8].copy_from_slice(&title.to_le_bytes());
            // SAFETY: this test owns a complete, writable settings block.
            unsafe { applying(block.as_mut_ptr()) };
            i32::from_le_bytes(block[0x4c4..0x4c8].try_into().unwrap())
        };
        load(path.clone());
        assert_eq!(apply(0), 0);
        for (actions, saved, title, current, next) in [
            (&[LEFT][..], "ultra", 0, 0, 3),
            (&[RIGHT, RIGHT][..], "low", 1, 3, 0),
            (&[LEFT][..], "default", 1, 0, 1),
        ] {
            {
                let mut guard = state();
                let s = guard.as_mut().unwrap();
                s.live = true;
                s.menu.page = 1;
                let rows = on_page(s, 1);
                let row = rows.iter()
                    .position(|&i| s.opts[i].def.key == "reflection_quality")
                    .unwrap();
                s.menu.cursor[1] = row;
                act_on(s, CONFIRM);
                for &action in actions {
                    act_on(s, action);
                }
                act_on(s, CONFIRM);
                let opt = &s.opts[rows[row]];
                assert_eq!(when_text(opt.when(s.live)).0, "next start");
                assert_ne!(opt.wanted, opt.running);
                assert_eq!(opt.queued, None);
                assert!(!QUEUED.load(Ordering::Acquire));
            }
            assert_eq!(apply(title), current);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("[untested]\nreflection_quality = {saved}\n")
            );
            load(path.clone());
            assert_eq!(apply(1), next);
        }

        let mut guard = state();
        let s = guard.as_mut().unwrap();
        s.live = true;
        for (key, when) in [("mirror_quality", When::Reset), ("particle_quality", When::Now)] {
            let i = s.opts.iter().position(|o| o.def.key == key).unwrap();
            assert_eq!(s.opts[i].when(s.live), when);
            change(s, i, Some(1));
            assert_eq!(s.opts[i].queued, Some(Some(1)));
            assert!(QUEUED.swap(false, Ordering::AcqRel));
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    /// The screen effects' help texts carry their warnings: each is shown whole in the
    /// panel's rows for it, and each label fits before the value's column.
    #[test]
    fn the_screen_effects_help_fits_the_panel() {
        for key in ["depth_of_field", "vignette", "aim_vignette", "dark_edges", "heat_haze", "lens_flares"] {
            let def = larp_game::settings::SETTINGS.iter().find(|s| s.key == key).expect(key);
            let about = wrap(def.about, (COLUMNS - 2) as usize);
            assert!(about.len() <= ABOUT_ROWS, "{key}: {about:?}");
            assert!(def.about.starts_with("Experimental"), "{key}");
            assert!(def.label.chars().count() < usize::from(VALUE_AT - LABEL_AT), "{key}");
        }
        for key in ["display_sync", "upscaler_mode"] {
            let def = larp_game::settings::SETTINGS.iter().find(|s| s.key == key).expect(key);
            let about = wrap(def.about, (COLUMNS - 2) as usize);
            assert!(about.len() <= ABOUT_ROWS, "{key}: {about:?}");
            assert!(def.label.chars().count() < usize::from(VALUE_AT - LABEL_AT), "{key}");
        }
    }

    static TAB_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn coop_tab_is_absent_when_inactive_and_fits_panel_when_active() {
        let _lock = TAB_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        use crate::settings::{
            CoopMenuHooks, CoopMenuSnapshot, register_coop_menu, unregister_coop_menu,
            unregister_world_menu,
        };

        // Inactive: zero UI change (3 tabs, exact original column layout).
        unregister_world_menu();
        unregister_coop_menu();
        assert_eq!(page_count(), 3);
        let solo_bar = title_bar(Tab::Picture, &active_tabs());
        assert_eq!(solo_bar.spans.len(), 4); // "Settings" + 3 tabs
        assert!(!solo_bar.spans.iter().any(|sp| sp.text.contains("Co-op")));

        // Active: 4th Co-op tab fits inside COLUMNS = 76 and wires callbacks cleanly.
        static HUD_FLAG: AtomicBool = AtomicBool::new(true);
        static WORLD_FLAG: AtomicBool = AtomicBool::new(true);
        static TP_CALLS: AtomicU32 = AtomicU32::new(0);

        fn mock_snap() -> CoopMenuSnapshot {
            CoopMenuSnapshot {
                status_line: "Host :27060 (2/8)".into(),
                hud_enabled: HUD_FLAG.load(Ordering::Relaxed),
                world_sync_enabled: WORLD_FLAG.load(Ordering::Relaxed),
                peer_count: 1,
                closest_peer_label: Some("Alice (42m)".into()),
            }
        }
        fn mock_hud(on: bool) {
            HUD_FLAG.store(on, Ordering::Relaxed);
        }
        fn mock_world(on: bool) {
            WORLD_FLAG.store(on, Ordering::Relaxed);
        }
        fn mock_tp() -> String {
            TP_CALLS.fetch_add(1, Ordering::Relaxed);
            "Teleporting to Alice (42m)...".into()
        }

        register_coop_menu(CoopMenuHooks {
            snapshot: mock_snap,
            set_hud: mock_hud,
            set_world_sync: mock_world,
            teleport_to_peer: mock_tp,
        });
        assert_eq!(page_count(), 4);
        let coop_idx = active_tabs().iter().position(|&t| t == Tab::Coop).unwrap();
        let coop_bar = title_bar(Tab::Coop, &active_tabs());
        assert_eq!(coop_bar.spans.len(), 5);
        for sp in &coop_bar.spans {
            assert!(
                usize::from(sp.column) + sp.text.chars().count() <= usize::from(COLUMNS),
                "span {:?} overflows panel width {COLUMNS}",
                sp
            );
        }
        let snap = mock_snap();
        for item in COOP_ROWS {
            let (label, _, _, about_text) = coop_row_view(item, &snap);
            assert!(label.chars().count() < usize::from(VALUE_AT - LABEL_AT));
            assert!(wrap(about_text, (COLUMNS - 2) as usize).len() <= ABOUT_ROWS);
        }

        // Exercise interactive Co-op rows via `act_on_coop`.
        let mut s = State {
            path: std::path::PathBuf::new(),
            file: file::File::parse(""),
            opts: Vec::new(),
            perf_loc_wanted: None,
            perf_loc_env: None,
            menu: Menu { open: true, page: coop_idx, ..Default::default() },
            manager: None,
            live: false,
            applied: false,
        };
        // Toggle Co-op HUD from on -> off.
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert!(!HUD_FLAG.load(Ordering::Relaxed));

        // Move to World Sync and toggle on -> off.
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, LEFT);
        act_on(&mut s, CONFIRM);
        assert!(!WORLD_FLAG.load(Ordering::Relaxed));

        // Move to Teleport to Peer and trigger one-shot action.
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(TP_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Teleporting to Alice (42m)..."));

        unregister_coop_menu();
        assert_eq!(page_count(), 3);
    }

    #[test]
    fn world_tab_and_f9_location_row_fit_panel_and_dispatch_live() {
        let _lock = TAB_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
        use crate::settings::{
            CoopMenuHooks, CoopMenuSnapshot, WorldFreeCamFov, WorldFreeCamSpeed,
            WorldLocationPreset, WorldMenuHooks, WorldMenuSnapshot, WorldTimeOverride,
            WorldWeatherOverride, register_coop_menu, register_world_menu, unregister_coop_menu,
            unregister_world_menu,
        };

        static W_WEATHER: AtomicUsize = AtomicUsize::new(0);
        static W_TIME: AtomicUsize = AtomicUsize::new(0);
        static W_FREEZE: AtomicBool = AtomicBool::new(false);
        static W_CLEAN_HUD: AtomicBool = AtomicBool::new(false);
        static W_FREECAM: AtomicBool = AtomicBool::new(false);
        static W_FREECAM_SPEED: AtomicUsize = AtomicUsize::new(1);
        static W_FREECAM_FOV: AtomicUsize = AtomicUsize::new(1);
        static W_SHOT_CALLS: AtomicU32 = AtomicU32::new(0);
        static W_LOC: AtomicUsize = AtomicUsize::new(0);
        static W_WP_CALLS: AtomicU32 = AtomicU32::new(0);
        static W_LOC_CALLS: AtomicU32 = AtomicU32::new(0);
        static W_REPAIR_CALLS: AtomicU32 = AtomicU32::new(0);
        static W_WANTED_CALLS: AtomicU32 = AtomicU32::new(0);

        W_WEATHER.store(0, Ordering::Relaxed);
        W_TIME.store(0, Ordering::Relaxed);
        W_FREEZE.store(false, Ordering::Relaxed);
        W_CLEAN_HUD.store(false, Ordering::Relaxed);
        W_FREECAM.store(false, Ordering::Relaxed);
        W_FREECAM_SPEED.store(WorldFreeCamSpeed::Normal as usize, Ordering::Relaxed);
        W_FREECAM_FOV.store(WorldFreeCamFov::Fov50 as usize, Ordering::Relaxed);
        W_SHOT_CALLS.store(0, Ordering::Relaxed);
        W_LOC.store(0, Ordering::Relaxed);
        W_WP_CALLS.store(0, Ordering::Relaxed);
        W_LOC_CALLS.store(0, Ordering::Relaxed);
        W_REPAIR_CALLS.store(0, Ordering::Relaxed);
        W_WANTED_CALLS.store(0, Ordering::Relaxed);

        fn mock_world_snap() -> WorldMenuSnapshot {
            WorldMenuSnapshot {
                status_line: "Photo-Studio & World | HUD: F11 | Shot: F12".into(),
                weather: WorldWeatherOverride::from_index(W_WEATHER.load(Ordering::Relaxed)),
                time: WorldTimeOverride::from_index(W_TIME.load(Ordering::Relaxed)),
                freeze_time: W_FREEZE.load(Ordering::Relaxed),
                clean_hud: W_CLEAN_HUD.load(Ordering::Relaxed),
                freecam: W_FREECAM.load(Ordering::Relaxed),
                freecam_speed: WorldFreeCamSpeed::from_index(W_FREECAM_SPEED.load(Ordering::Relaxed)),
                freecam_fov: WorldFreeCamFov::from_index(W_FREECAM_FOV.load(Ordering::Relaxed)),
                location: WorldLocationPreset::from_index(W_LOC.load(Ordering::Relaxed)),
                script_vm_ready: true,
            }
        }
        fn mock_set_weather(w: WorldWeatherOverride) -> String {
            W_WEATHER.store(w as usize, Ordering::Relaxed);
            format!("Weather -> {}", w.label())
        }
        fn mock_set_time(t: WorldTimeOverride) -> String {
            W_TIME.store(t as usize, Ordering::Relaxed);
            format!("Time -> {}", t.label())
        }
        fn mock_set_freeze_time(on: bool) -> String {
            W_FREEZE.store(on, Ordering::Relaxed);
            format!("Freeze time -> {}", if on { "On" } else { "Off" })
        }
        fn mock_set_clean_hud(on: bool) -> String {
            W_CLEAN_HUD.store(on, Ordering::Relaxed);
            format!("Clean HUD -> {}", if on { "On" } else { "Off" })
        }
        fn mock_set_freecam(on: bool) -> String {
            W_FREECAM.store(on, Ordering::Relaxed);
            format!("Free-Cam -> {}", if on { "On" } else { "Off" })
        }
        fn mock_set_freecam_speed(speed: WorldFreeCamSpeed) -> String {
            W_FREECAM_SPEED.store(speed as usize, Ordering::Relaxed);
            format!("Free-Cam speed -> {}", speed.label())
        }
        fn mock_set_freecam_fov(fov: WorldFreeCamFov) -> String {
            W_FREECAM_FOV.store(fov as usize, Ordering::Relaxed);
            format!("Free-Cam FOV -> {}", fov.label())
        }
        fn mock_take_screenshot() -> String {
            W_SHOT_CALLS.fetch_add(1, Ordering::Relaxed);
            "Capturing lossless PNG screenshot (F12)...".into()
        }
        fn mock_tp_waypoint() -> String {
            W_WP_CALLS.fetch_add(1, Ordering::Relaxed);
            "Teleporting to waypoint...".into()
        }
        fn mock_tp_location(loc: WorldLocationPreset) -> String {
            W_LOC.store(loc as usize, Ordering::Relaxed);
            W_LOC_CALLS.fetch_add(1, Ordering::Relaxed);
            format!("Teleporting: {}", loc.label())
        }
        fn mock_repair() -> String {
            W_REPAIR_CALLS.fetch_add(1, Ordering::Relaxed);
            "Repairing vehicle...".into()
        }
        fn mock_clear_wanted() -> String {
            W_WANTED_CALLS.fetch_add(1, Ordering::Relaxed);
            "Clearing wanted level...".into()
        }
        fn dummy_coop_snap() -> CoopMenuSnapshot {
            CoopMenuSnapshot {
                status_line: "Host".into(),
                hud_enabled: true,
                world_sync_enabled: true,
                peer_count: 0,
                closest_peer_label: None,
            }
        }

        register_world_menu(WorldMenuHooks {
            snapshot: mock_world_snap,
            set_weather: mock_set_weather,
            set_time: mock_set_time,
            set_freeze_time: mock_set_freeze_time,
            set_clean_hud: mock_set_clean_hud,
            set_freecam: mock_set_freecam,
            set_freecam_speed: mock_set_freecam_speed,
            set_freecam_fov: mock_set_freecam_fov,
            take_screenshot: mock_take_screenshot,
            teleport_waypoint: mock_tp_waypoint,
            teleport_location: mock_tp_location,
            repair_vehicle: mock_repair,
            clear_wanted: mock_clear_wanted,
        });
        register_coop_menu(CoopMenuHooks {
            snapshot: dummy_coop_snap,
            set_hud: |_| {},
            set_world_sync: |_| {},
            teleport_to_peer: || String::new(),
        });

        // All 5 tabs (Picture, Untested, Controls, World, Co-op) must fit within COLUMNS = 76 without overlap.
        let tabs = active_tabs();
        assert_eq!(tabs, vec![Tab::Picture, Tab::Untested, Tab::Controls, Tab::World, Tab::Coop]);
        let bar = title_bar(Tab::World, &tabs);
        assert_eq!(bar.spans.len(), 6);
        for win in bar.spans.windows(2) {
            let prev_end = usize::from(win[0].column) + win[0].text.chars().count();
            assert!(prev_end <= usize::from(win[1].column), "overlap between {:?} and {:?}", win[0], win[1]);
        }
        for sp in &bar.spans {
            assert!(usize::from(sp.column) + sp.text.chars().count() <= usize::from(COLUMNS));
        }

        assert_eq!(WORLD_ROWS.len(), 12);
        assert!(WORLD_ROWS.len() <= VISIBLE, "World + Photo-Studio rows should fit without scrolling");
        let snap = mock_world_snap();
        for item in WORLD_ROWS {
            let (label, value, _, about_text) = world_row_view(item, &snap);
            assert!(label.chars().count() < usize::from(VALUE_AT - LABEL_AT), "{item:?}");
            assert!(value.chars().count() < usize::from(WHEN_AT - VALUE_AT), "{item:?}");
            assert!(wrap(about_text, (COLUMNS - 2) as usize).len() <= ABOUT_ROWS, "{item:?}");
            for ready in [true, false] {
                let (effect_text, _) = world_row_effect(item, ready);
                assert!(wrap(effect_text, (COLUMNS - 2) as usize).len() <= EFFECT_ROWS, "{item:?} ready={ready}");
            }
        }
        // Every preset label inside "< ... >" must fit between VALUE_AT and WHEN_AT.
        for loc in WorldLocationPreset::ALL {
            let edit_text = format!("< {} >", loc.label());
            assert!(
                usize::from(VALUE_AT) + edit_text.chars().count() < usize::from(WHEN_AT),
                "location edit text {edit_text:?} overflows WHEN_AT"
            );
        }
        for speed in WorldFreeCamSpeed::ALL {
            let edit_text = format!("< {} >", speed.label());
            assert!(usize::from(VALUE_AT) + edit_text.chars().count() < usize::from(WHEN_AT));
        }
        for fov in WorldFreeCamFov::ALL {
            let edit_text = format!("< {} >", fov.label());
            assert!(usize::from(VALUE_AT) + edit_text.chars().count() < usize::from(WHEN_AT));
        }

        // Exercise interactive World + Photo-Studio controls across all 12 rows!
        let world_idx = tabs.iter().position(|&t| t == Tab::World).unwrap();
        let mut s = open_menu();
        s.menu.page = world_idx;

        // 1. Weather -> Sunny
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_WEATHER.load(Ordering::Relaxed), WorldWeatherOverride::Sunny as usize);

        // 2. Time -> Dawn
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_TIME.load(Ordering::Relaxed), WorldTimeOverride::Dawn as usize);

        // 3. Freeze time -> On
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert!(W_FREEZE.load(Ordering::Relaxed));

        // 4. Clean HUD -> On
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert!(W_CLEAN_HUD.load(Ordering::Relaxed));

        // 5. Free-Cam -> On
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert!(W_FREECAM.load(Ordering::Relaxed));

        // 6. Free-Cam speed -> 2.0x (Fast)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_FREECAM_SPEED.load(Ordering::Relaxed), WorldFreeCamSpeed::Fast as usize);

        // 7. Free-Cam FOV -> 65
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_FREECAM_FOV.load(Ordering::Relaxed), WorldFreeCamFov::Fov65 as usize);

        // 8. Take screenshot (F12) (immediate one-shot action)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_SHOT_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Capturing lossless PNG screenshot (F12)..."));

        // 9. Teleport to waypoint (immediate one-shot action)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_WP_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Teleporting to waypoint..."));

        // 10. Location preset (selector -> Downtown Vice City -> Enter teleports)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        act_on(&mut s, RIGHT);
        act_on(&mut s, RIGHT);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_LOC.load(Ordering::Relaxed), WorldLocationPreset::DowntownViceCity as usize);
        assert_eq!(W_LOC_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Teleporting: Downtown Vice City"));

        // 11. Repair & clean vehicle (immediate one-shot action)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_REPAIR_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Repairing vehicle..."));

        // 12. Clear wanted level (immediate one-shot action)
        act_on(&mut s, DOWN);
        act_on(&mut s, CONFIRM);
        assert_eq!(W_WANTED_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(s.menu.note.as_deref(), Some("Clearing wanted level..."));

        // Exercise Picture -> F9 location row (off -> district -> coords) + persistence!
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-f9-loc-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let ini = dir.join("settings.ini");
        std::fs::write(&ini, "[picture]\n").unwrap();
        let mut sp = open_menu();
        sp.path = ini.clone();
        sp.file = file::File::parse("[picture]\n");
        sp.opts = crate::settings::options(&sp.path, &sp.file);
        let rows = setting_rows(&sp, 0);
        let loc_idx = rows.iter().position(|&r| r == SettingRow::PerfOverlayLoc).expect("F9 location row on Picture");
        overlay::ask_panel_loc(LocationMode::Off);
        sp.menu.page = 0;
        sp.menu.cursor[0] = loc_idx;
        act_on(&mut sp, CONFIRM);
        act_on(&mut sp, RIGHT); // off -> district
        act_on(&mut sp, CONFIRM);
        assert_eq!(overlay::panel_loc(), LocationMode::District);
        assert!(std::fs::read_to_string(&ini).unwrap().contains("perf_overlay_loc = district"));

        act_on(&mut sp, CONFIRM);
        act_on(&mut sp, RIGHT); // district -> coords
        act_on(&mut sp, CONFIRM);
        assert_eq!(overlay::panel_loc(), LocationMode::Coords);
        assert!(std::fs::read_to_string(&ini).unwrap().contains("perf_overlay_loc = coords"));

        overlay::ask_panel_loc(LocationMode::Off);
        let _ = std::fs::remove_file(&ini);
        let _ = std::fs::remove_dir(&dir);
        unregister_coop_menu();
        unregister_world_menu();
    }

    #[test]
    fn hdr_picture_rows_fit_menu_width_and_preserve_absinth_rows() {
        let s = State {
            path: std::path::PathBuf::new(),
            file: file::File::parse(""),
            opts: crate::settings::options(std::path::Path::new("settings.ini"), &file::File::parse("")),
            perf_loc_wanted: None,
            perf_loc_env: None,
            menu: Menu::default(),
            manager: None,
            live: true,
            applied: false,
        };
        let rows = setting_rows(&s, 0);
        let keys: Vec<&str> = rows
            .iter()
            .map(|r| match r {
                SettingRow::Opt(i) => s.opts[*i].def.key,
                SettingRow::PerfOverlayLoc => "perf_overlay_loc",
            })
            .collect();
        let hdr_pos = keys.iter().position(|&k| k == "hdr").expect("hdr row");
        assert_eq!(
            &keys[hdr_pos + 1..hdr_pos + 5],
            ["hdr_peak_brightness", "hdr_black_level", "hdr_brightness", "hdr_paper_white"]
        );
        // Existing Absinth Picture rows remain present.
        for key in ["panel_scale", "panel_pos", "panel_opacity", "perf_overlay_loc"] {
            assert!(keys.contains(&key), "missing Absinth Picture row {key}");
        }
        // Every HDR row label, edit value, and description fits COLUMNS = 76 cleanly.
        for key in ["hdr", "hdr_peak_brightness", "hdr_black_level", "hdr_brightness", "hdr_paper_white"] {
            let o = s.opts.iter().find(|o| o.def.key == key).expect(key);
            assert!(
                o.def.label.chars().count() < usize::from(VALUE_AT - LABEL_AT),
                "{key} label overflows: {}",
                o.def.label
            );
            assert!(
                wrap(o.def.about, (COLUMNS - 2) as usize).len() <= ABOUT_ROWS,
                "{key} about exceeds {ABOUT_ROWS} rows"
            );
            for idx in 0..o.def.choices.len() {
                let edit_text = format!("< {} >", o.text(Some(idx)));
                assert!(
                    edit_text.chars().count() < usize::from(WHEN_AT - VALUE_AT),
                    "{key} value {edit_text:?} overflows value column"
                );
            }
        }
    }
}
