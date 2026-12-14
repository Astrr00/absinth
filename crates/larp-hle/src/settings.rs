//! The layer's settings for the title (`larp_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`larp_game::settings::When::Reset`).
//!
//! The same way, once the world draws, the HDR black level is given one
//! step off for a frame and then back, so the title's HDR picture takes its
//! HDR settings at a start where it would not (`hdr_step`).
//!
//! An option the title takes only at its start (the output size) is given
//! at the launch by its environment variable and is in neither the file nor
//! the menu (`larp_game::settings::Setting::at_launch`).

mod file;
mod menu;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, Ordering};

use larp_game::hooks::SettingsManager;
use larp_game::settings::{
    BLOCK_SIZE, Kind, SETTINGS, ScreenEffect, Setting, Target, UPSCALER_SCALE_MAX_PERCENT,
    UPSCALER_SCALE_MIN_PERCENT, When, parse_upscaler_percent, parse_upscaler_scale, size, size_of,
};

pub(crate) use menu::{BACK_PADS, BackPads, PAD_BACK, SCRIPT_BACK, input_with_pad_ids};
pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, RIGHT, TOGGLE, UP, input,
    input_with_keys,
};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

const UPSCALER_PERCENT_COUNT: usize =
    (UPSCALER_SCALE_MAX_PERCENT - UPSCALER_SCALE_MIN_PERCENT) as usize + 1;

fn custom_upscaler_percent(def: &Setting, index: usize) -> Option<u8> {
    if def.target == Target::UpscalerScale && index >= def.choices.len() {
        let offset = index - def.choices.len();
        (offset < UPSCALER_PERCENT_COUNT).then_some(UPSCALER_SCALE_MIN_PERCENT + offset as u8)
    } else {
        None
    }
}

fn pick_count(def: &Setting) -> usize {
    match def.target {
        Target::UpscalerScale => def.choices.len() + UPSCALER_PERCENT_COUNT,
        _ => def.choices.len(),
    }
}

fn pick_value(def: &Setting, pick: Pick) -> Option<f64> {
    pick.and_then(|i| {
        if let Some(c) = def.choices.get(i) {
            Some(c.value)
        } else {
            custom_upscaler_percent(def, i).map(|pct| f64::from(pct) / 100.0)
        }
    })
}

fn pick_save_text(def: &Setting, pick: Pick) -> String {
    match pick {
        None => "default".to_owned(),
        Some(i) if let Some(c) = def.choices.get(i) => c.text.to_owned(),
        Some(i) if let Some(pct) = custom_upscaler_percent(def, i) => format!("{pct}%"),
        Some(_) => "default".to_owned(),
    }
}

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
}

impl Opt {
    fn env_name(&self) -> Option<&'static str> {
        env_name(self.def)
    }

    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| pick_value(self.def, self.running))
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        match self.def.when {
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if matches!(self.def.target, Target::Upscaler | Target::UpscalerScale) && !larp_gpu::dlss::live() => {
                When::Start("none of DLSS, FSR and XeSS is there, or no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            None if self.def.target == Target::FirstPersonFov => "Game default".to_owned(),
            Some(i) if self.def.target == Target::DisplaySync => match self.def.choices[i].text {
                "vrr" => "FreeSync / G-SYNC",
                "vsync" => "VSync",
                _ => "Allow tearing",
            }
            .to_owned(),
            Some(i) if self.def.target == Target::FirstPersonFov => format!("{} deg", self.def.choices[i].text),
            Some(i) if self.def.target == Target::HdrPaperWhite || self.def.key == "hdr_peak_brightness" => {
                format!("{} nits", self.def.choices[i].text)
            }
            Some(i) if matches!(self.def.target, Target::Upscaler) && self.def.choices[i].text == "off" => {
                "Game Default (TAAU)".to_owned()
            }
            Some(i) if let Some(pct) = custom_upscaler_percent(self.def, i) => format!("{pct}%"),
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    /// Saved `perf_overlay_loc` choice from `settings.ini` (`None` = default/`off`).
    perf_loc_wanted: Option<larp_gpu::overlay::LocationMode>,
    /// `LARP_PERF_OVERLAY_LOC` environment override, if valid.
    perf_loc_env: Option<(String, larp_gpu::overlay::LocationMode)>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);

// Whole degrees, with zero reserved for the game's own camera. The camera
// reads this on its hot path, including during an uncommitted F10 preview.
static FIRST_PERSON_FOV: AtomicU8 = AtomicU8::new(0);

// The weather options of the F10 menu, read by `apps/larp` on the title's
// thread every frame. 0 (and, for the rain chance, `u8::MAX`): left at
// default, so the environment's value counts.
static WEATHER_SEASONS: AtomicU8 = AtomicU8::new(0);
static RAIN_CHANCE: AtomicU8 = AtomicU8::new(u8::MAX);
static RAIN_FIX: AtomicU8 = AtomicU8::new(0);
// Tenths (10 = x1); 0: default.
static RAIN_LENGTH: AtomicU8 = AtomicU8::new(0);
static HURRICANES: AtomicU8 = AtomicU8::new(0);
// Percent (100 = as the game); 0: default.
static DAY_LENGTH: AtomicU16 = AtomicU16::new(0);
static NIGHT_LENGTH: AtomicU16 = AtomicU16::new(0);
// 0 as the game (or default), 1 less / more, 2 none / all day.
static FOG: AtomicU8 = AtomicU8::new(0);
static CLOUDS: AtomicU8 = AtomicU8::new(0);
static WET_SEASON_RAIN: AtomicU8 = AtomicU8::new(0);
// In-game days; 0: default.
static SEASON_DAYS: AtomicU8 = AtomicU8::new(0);
// Counts every change of the shuffle choice.
static SHUFFLES: AtomicU8 = AtomicU8::new(0);
static SHUFFLE_CHOICE: AtomicU8 = AtomicU8::new(0);
// The preview tool: its choice (0 off) and a count of its changes.
static PREVIEW_CHOICE: AtomicU8 = AtomicU8::new(0);
static PREVIEW_STEPS: AtomicU8 = AtomicU8::new(0);

/// The F10 menu's season mode: 1 the story's, 2 florida, 3 random; `None`
/// when left at default.
pub fn weather_seasons() -> Option<u8> {
    let v = WEATHER_SEASONS.load(Ordering::Relaxed);
    (v != 0).then_some(v)
}

/// The F10 menu's rain chance, 0 to 1; `None` when left at default.
pub fn rain_chance() -> Option<f32> {
    let v = RAIN_CHANCE.load(Ordering::Relaxed);
    (v <= 100).then(|| f32::from(v) / 100.0)
}

/// The F10 menu's rain fix switch; `None` when left at default.
pub fn rain_fix() -> Option<bool> {
    switch(&RAIN_FIX)
}

/// How many times longer rain lasts (1 = as the game); 1 when left at default.
pub fn rain_length() -> f32 {
    match RAIN_LENGTH.load(Ordering::Relaxed) {
        0 => 1.0,
        v => f32::from(v) / 10.0,
    }
}

/// The F10 menu's hurricane switch; off when left at default.
pub fn hurricanes() -> bool {
    switch(&HURRICANES) == Some(true)
}

/// How long the day and the night last against the title's clock (1 = as the
/// game), each 1 when left at default.
pub fn day_night_length() -> (f32, f32) {
    let get = |a: &AtomicU16| match a.load(Ordering::Relaxed) {
        0 => 1.0,
        v => f32::from(v) / 100.0,
    };
    (get(&DAY_LENGTH), get(&NIGHT_LENGTH))
}

/// The F10 menu's weather type choices: (fog, clouds, wet season rain), each
/// 0 as the game, 1 less / more, 2 none / all day.
pub fn weather_types() -> (u8, u8, u8) {
    let get = |a: &AtomicU8| a.load(Ordering::Relaxed).min(2);
    (get(&FOG), get(&CLOUDS), get(&WET_SEASON_RAIN))
}

/// The F10 menu's season length in in-game days; `None` when left at default.
pub fn season_days() -> Option<i32> {
    match SEASON_DAYS.load(Ordering::Relaxed) {
        0 => None,
        v => Some(i32::from(v)),
    }
}

/// Counts the times the F10 shuffle choice was changed (wraps): a new count
/// asks for a new season now.
pub fn season_shuffles() -> u8 {
    SHUFFLES.load(Ordering::Relaxed)
}

/// The F10 weather preview tool: whether it is on, and a count of its
/// changes (each new count: the next weather kind).
pub fn weather_preview() -> (bool, u8) {
    (PREVIEW_CHOICE.load(Ordering::Relaxed) != 0, PREVIEW_STEPS.load(Ordering::Relaxed))
}

fn switch(a: &AtomicU8) -> Option<bool> {
    match a.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

fn store_switch(a: &AtomicU8, value: Option<f64>) {
    a.store(value.map_or(0, |v| if v >= 0.5 { 2 } else { 1 }), Ordering::Relaxed);
}

/// Horizontal first-person FOV at 16:9, or None to leave the game in control.
pub fn first_person_fov() -> Option<f32> {
    let degrees = FIRST_PERSON_FOV.load(Ordering::Relaxed);
    (degrees != 0).then_some(f32::from(degrees))
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(value))
    {
        return Some(Some(i));
    }
    if s.target == Target::UpscalerScale
        && let Some(pct) = parse_upscaler_percent(value)
    {
        let idx = s.choices.len() + usize::from(pct - UPSCALER_SCALE_MIN_PERCENT);
        return Some(Some(idx));
    }
    // A choice saved under its first word before it was renamed ("florida" for
    // "florida overhaul").
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.contains(' ') && c.text.split(' ').next().is_some_and(|w| w.eq_ignore_ascii_case(value)))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// LARP_PANEL_SCALE accepts either a percentage (120 or 120%) or the
/// equivalent factor (1.2). A bare percentage is unique to this setting.
fn parse_panel_scale_env(text: &str) -> Option<f64> {
    let text = text.trim();
    if let Ok(percent) = text.parse::<f64>()
        && (75.0..=200.0).contains(&percent)
    {
        return Some(percent / 100.0);
    }
    parse_scale_env(text, 0.75, 2.0)
}

fn parse_scale_env(text: &str, min: f64, max: f64) -> Option<f64> {
    let t = text.trim();
    let v = if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? / 100.0
    } else {
        t.parse::<f64>().ok()?
    };
    (v.is_finite() && (min..=max).contains(&v)).then_some(v)
}

fn env_name(s: &Setting) -> Option<&'static str> {
    if s.target == Target::HdrPaperWhite && let Some((name, _)) = larp_gpu::hdr::paper_white_env() {
        return Some(name);
    }
    s.env
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = env_name(s)?;
    let text = std::env::var(var).ok()?;
    let value = match s.target {
        Target::UpscalerScale => {
            parse_upscaler_scale(&text).or_else(|| parse_scale_env(&text, 0.33, 1.0))
        }
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|r| (1..=1000).contains(r))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // also leaves the title's upscaler unhooked
        // (`larp_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            "3" if s.target == Target::Upscaler => Some(3.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        // DLSS sharpening filter: rcas (0) or cas (1).
        Target::Sharpener => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "rcas" => Some(0.0),
            "1" | "cas" => Some(1.0),
            _ => None,
        },
        // One of the option's own values, by its text.
        Target::Reflex => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        // `default` explicitly overrides settings.ini back to Mode::Default ("no tearing").
        Target::DisplaySync => match text.trim() {
            t if t.eq_ignore_ascii_case("default") => Some(0.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        Target::FrameWarp => larp_gpu::framewarp::Mode::parse(&text).map(|m| f64::from(m as u8)),
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three.
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // One of the title's sizes, by its text (`2560x1440`).
        Target::OutputSize { .. } => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail | Target::FirstPerson => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        Target::RayReconstruction | Target::ScreenEffect(_) | Target::LensFlares | Target::Hdr => {
            match text.trim().to_ascii_lowercase().as_str() {
                "0" | "off" | "false" | "no" => Some(0.0),
                "1" | "on" | "true" | "yes" => Some(1.0),
                _ => None,
            }
        }
        Target::DisplayMode => match text.trim().to_ascii_lowercase().as_str() {
            "windowed" | "window" | "0" => Some(0.0),
            "borderless" | "borderless-fullscreen" | "borderless_fullscreen" | "fullscreen" | "exclusive" | "1" => {
                Some(1.0)
            }
            _ => None,
        },
        Target::FirstPersonFov => None,
        Target::DrawScale => parse_scale_env(&text, 0.20, 1.50),
        Target::CrowdDensity | Target::TrafficDensity => parse_scale_env(&text, 0.0, 1.50),
        Target::PanelScale => parse_panel_scale_env(&text),
        Target::PanelPos => larp_gpu::overlay::CornerPos::parse(&text).map(|p| f64::from(p as u32)),
        Target::PanelOpacity => larp_gpu::overlay::parse_panel_opacity(&text).map(f64::from),
        Target::HdrPaperWhite => larp_gpu::hdr::paper_white_env().map(|(_, nits)| f64::from(nits)),
        Target::WeatherSeasons
        | Target::RainChance
        | Target::RainFix
        | Target::RainLength
        | Target::Hurricanes
        | Target::DayLength
        | Target::NightLength
        | Target::Fog
        | Target::Clouds
        | Target::WetSeasonRain
        | Target::SeasonDays
        | Target::ShuffleSeason
        | Target::WeatherPreview => None,
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use larp_gpu::reflex::{self, Mode};
    match target {
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::FrameWarp => larp_gpu::framewarp::set_mode(larp_gpu::framewarp::Mode::from_u8(
            value.unwrap_or(0.0) as u8,
        )),
        Target::FrameGeneration => {
            larp_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => larp_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalerScale => larp_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::Sharpening => larp_gpu::sharpen::ask(value.unwrap_or(0.2)),
        Target::Sharpener => larp_gpu::sharpen::ask_mode(value.unwrap_or(0.0) as u32),
        Target::RayReconstruction => larp_gpu::rr::ask(value.map(|v| v != 0.0)),
        Target::FrameGenerator => larp_gpu::dlssfg::ask_generator(value.map(|v| v as u32)),
        Target::TextureDetail => larp_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::FirstPersonFov => FIRST_PERSON_FOV.store(value.unwrap_or(0.0) as u8, Ordering::Relaxed),
        // Read once, at the first translation; the aim vignette by `apps/larp` through
        // [`screen_effect_kept`].
        Target::ScreenEffect(effect) => {
            let kept = value.is_none_or(|v| v >= 0.5);
            match effect {
                ScreenEffect::DepthOfField => larp_gpu::shader_cache::ask_depth_of_field(kept),
                ScreenEffect::Vignette => larp_gpu::shader_cache::ask_vignette(kept),
                ScreenEffect::DarkEdges => larp_gpu::shader_cache::ask_dark_edges(kept),
                ScreenEffect::HeatHaze => larp_gpu::shader_cache::ask_heat_haze(kept),
                ScreenEffect::AimVignette => {}
            }
        }
        Target::LensFlares => crate::screenfx::set_lens_flares(value.is_none_or(|v| v >= 0.5)),
        // Borderless fullscreen by default unless windowed is chosen.
        Target::DisplayMode => larp_gpu::ask_display_mode(value.is_none_or(|v| v >= 0.5)),
        Target::DisplaySync => {
            use larp_gpu::display_sync::Mode;
            larp_gpu::display_sync::ask(match value {
                Some(1.0) => Mode::Vrr,
                Some(2.0) => Mode::Vsync,
                Some(3.0) => Mode::Tearing,
                _ => Mode::Default,
            });
        }
        Target::Hdr => larp_gpu::hdr::ask_hdr(value.is_some_and(|v| v >= 0.5)),
        Target::HdrPaperWhite => larp_gpu::hdr::ask_paper_white(value.map(|v| v as f32)),
        Target::CrowdDensity => crate::population::set_crowd(value.map(|v| v as f32)),
        Target::TrafficDensity => crate::population::set_traffic(value.map(|v| v as f32)),
        Target::PanelScale => larp_gpu::overlay::ask_panel_scale((value.unwrap_or(1.0) * 100.0).round() as u32),
        Target::PanelPos => larp_gpu::overlay::ask_panel_pos(
            larp_gpu::overlay::CornerPos::from_u32(value.unwrap_or(0.0).round() as u32),
        ),
        Target::PanelOpacity => larp_gpu::overlay::ask_panel_opacity(
            value.map_or(larp_gpu::overlay::DEFAULT_PANEL_OPACITY, |v| v.round() as u32),
        ),
        Target::WeatherSeasons => WEATHER_SEASONS.store(value.map_or(0, |v| v as u8), Ordering::Relaxed),
        Target::RainChance => {
            RAIN_CHANCE.store(value.map_or(u8::MAX, |v| (v * 100.0).round().clamp(0.0, 100.0) as u8), Ordering::Relaxed)
        }
        Target::RainFix => store_switch(&RAIN_FIX, value),
        Target::Hurricanes => store_switch(&HURRICANES, value),
        Target::RainLength => {
            RAIN_LENGTH.store(value.map_or(0, |v| (v * 10.0).round().clamp(10.0, 50.0) as u8), Ordering::Relaxed)
        }
        Target::DayLength => {
            DAY_LENGTH.store(value.map_or(0, |v| (v * 100.0).round().clamp(25.0, 1000.0) as u16), Ordering::Relaxed)
        }
        Target::NightLength => {
            NIGHT_LENGTH.store(value.map_or(0, |v| (v * 100.0).round().clamp(25.0, 1000.0) as u16), Ordering::Relaxed)
        }
        Target::Fog => FOG.store(value.map_or(0, |v| v.round().clamp(0.0, 2.0) as u8), Ordering::Relaxed),
        Target::Clouds => CLOUDS.store(value.map_or(0, |v| v.round().clamp(0.0, 2.0) as u8), Ordering::Relaxed),
        Target::WetSeasonRain => {
            WET_SEASON_RAIN.store(value.map_or(0, |v| v.round().clamp(0.0, 2.0) as u8), Ordering::Relaxed)
        }
        Target::SeasonDays => SEASON_DAYS.store(value.map_or(0, |v| v.round().clamp(1.0, 30.0) as u8), Ordering::Relaxed),
        Target::WeatherPreview => {
            let choice = value.map_or(0, |v| v.round().clamp(0.0, 2.0) as u8);
            if PREVIEW_CHOICE.swap(choice, Ordering::Relaxed) != choice {
                PREVIEW_STEPS.fetch_add(1, Ordering::Relaxed);
            }
        }
        Target::ShuffleSeason => {
            // Any change counts; one while loading is before the weather's first
            // look (`apps/larp` `weather`), so it shuffles nothing.
            let choice = value.map_or(0, |v| v.round().clamp(0.0, 2.0) as u8);
            if SHUFFLE_CHOICE.swap(choice, Ordering::Relaxed) != choice {
                SHUFFLES.fetch_add(1, Ordering::Relaxed);
            }
        }
        Target::Field { .. } | Target::OutputSize { .. } | Target::DrawScale => {}
    }
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::Reflex => larp_gpu::reflex::status(),
        Target::FrameWarp => larp_gpu::framewarp::status(),
        Target::FrameGeneration => larp_gpu::dlssfg::status(),
        Target::Upscaler | Target::UpscalerScale => larp_gpu::dlss::status(),
        Target::Sharpening | Target::Sharpener => larp_gpu::sharpen::status(),
        Target::RayReconstruction => larp_gpu::rr::status(),
        Target::FrameGenerator => larp_gpu::dlssfg::status(),
        Target::TextureDetail => larp_gpu::cardmem::texture_drop_status(),
        Target::DisplayMode => larp_gpu::display_mode_status(),
        Target::DisplaySync => larp_gpu::display_sync::status(),
        Target::Hdr | Target::HdrPaperWhite => larp_gpu::hdr::status(),
        Target::CrowdDensity => crate::population::crowd_status(),
        Target::TrafficDensity => crate::population::traffic_status(),
        Target::FirstPerson
        | Target::FirstPersonFov
        | Target::ScreenEffect(_)
        | Target::LensFlares
        | Target::DrawScale
        | Target::PanelScale
        | Target::PanelPos
        | Target::PanelOpacity
        | Target::WeatherSeasons
        | Target::RainChance
        | Target::RainFix
        | Target::RainLength
        | Target::Hurricanes
        | Target::DayLength
        | Target::NightLength
        | Target::Fog
        | Target::Clouds
        | Target::WetSeasonRain
        | Target::SeasonDays
        | Target::ShuffleSeason
        | Target::WeatherPreview
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

fn read_settings(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.contains('\0') => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "settings.ini contains NUL bytes (expected UTF-8)",
        )),
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Flush a private sibling file, then check that the source has not changed
/// while writing. Never truncate a different writer's pending .ini.new file.
fn save(path: &Path, previous: Option<&str>, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let new = path.with_extension(format!("ini.{}.{id}.new", std::process::id()));
    let mut file = std::fs::File::create_new(&new)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if read_settings(path)?.as_deref() != previous {
            return Err(std::io::Error::other("settings.ini changed while saving"));
        }
        std::fs::rename(&new, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(new);
    }
    result
}

/// A launcher edit or a temporary sharing violation at startup can make the
/// in-memory file stale. Apply only the F10 choice to the latest readable text.
fn save_key(
    path: &Path,
    file: &mut file::File,
    key: &str,
    page: larp_game::settings::Page,
    value: &str,
) -> std::io::Result<()> {
    let previous = read_settings(path)?;
    let mut pending = match &previous {
        Some(text) => file::File::parse(text),
        None => file::File::parse(&file.text()),
    };
    pending.set(key, value, page);
    save(path, previous.as_deref(), &pending.text())?;
    *file = pending;
    Ok(())
}

fn save_choice(
    path: &Path,
    file: &mut file::File,
    def: &Setting,
    value: &str,
) -> std::io::Result<()> {
    save_key(path, file, def.key, def.page, value)
}

/// Offline translation needs the same screen effects as gameplay before
/// the first cache lookup. Do not create settings, initialize the F10 menu,
/// or apply unrelated options when preparing shaders.
pub fn prepare_screen_effects(path: &Path) {
    let text = read_settings(path).unwrap_or_else(|e| {
        tracing::warn!(error = ?e.kind(), "settings: could not read the screen effects for shader preparation, using defaults");
        None
    });
    let file = file::File::parse(text.as_deref().unwrap_or_default());
    for o in options(path, &file) {
        if matches!(o.def.target, Target::ScreenEffect(_)) {
            ours(o.def.target, o.written());
        }
    }
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
pub fn load(path: PathBuf) {
    load_file(path);
}

/// A line about the world shown under the F10 panel's title (the current
/// weather and season), set by whoever reads them (`apps/larp` `rain`).
/// Empty: no line.
static WORLD_LINE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Sets the F10 panel's world line ([`WORLD_LINE`]).
pub fn set_world_line(line: String) {
    *WORLD_LINE.lock().unwrap_or_else(|e| e.into_inner()) = line;
}

pub(crate) fn world_line() -> String {
    WORLD_LINE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Live Co-op status and toggle state displayed in the F10 `Co-op` tab when
/// Free-Roam Co-op is active (`LARP_COOP_MODE != off`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoopMenuSnapshot {
    pub status_line: String,
    pub hud_enabled: bool,
    pub world_sync_enabled: bool,
    pub peer_count: usize,
    pub closest_peer_label: Option<String>,
}

/// Runtime callbacks wired by `apps/larp` only while Co-op is active.
/// When unregistered (Co-op off), the F10 menu renders identically to solo mode.
#[derive(Clone, Copy)]
pub struct CoopMenuHooks {
    pub snapshot: fn() -> CoopMenuSnapshot,
    pub set_hud: fn(bool),
    pub set_world_sync: fn(bool),
    pub teleport_to_peer: fn() -> String,
}

static COOP_MENU: Mutex<Option<CoopMenuHooks>> = Mutex::new(None);

/// Exposes the live Co-op tab inside the F10 menu while Co-op is active.
pub fn register_coop_menu(hooks: CoopMenuHooks) {
    *COOP_MENU.lock().unwrap_or_else(|e| e.into_inner()) = Some(hooks);
}

/// Removes the Co-op tab from the F10 menu on Co-op shutdown.
pub fn unregister_coop_menu() {
    *COOP_MENU.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn coop_menu() -> Option<CoopMenuHooks> {
    *COOP_MENU.lock().unwrap_or_else(|e| e.into_inner())
}

/// Weather override presets selectable in the F10 `World` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldWeatherOverride {
    #[default]
    Auto = 0,
    Sunny = 1,
    Clear = 2,
    Overcast = 3,
    Rain = 4,
    Thunder = 5,
    Foggy = 6,
}

impl WorldWeatherOverride {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::Sunny,
        Self::Clear,
        Self::Overcast,
        Self::Rain,
        Self::Thunder,
        Self::Foggy,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Sunny => "Sunny",
            Self::Clear => "Clear",
            Self::Overcast => "Overcast",
            Self::Rain => "Rain",
            Self::Thunder => "Thunder",
            Self::Foggy => "Foggy",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Sunny,
            2 => Self::Clear,
            3 => Self::Overcast,
            4 => Self::Rain,
            5 => Self::Thunder,
            6 => Self::Foggy,
            _ => Self::Auto,
        }
    }
}

/// Time-of-day override presets selectable in the F10 `World` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldTimeOverride {
    #[default]
    Auto = 0,
    Dawn = 1,
    Noon = 2,
    Golden = 3,
    Night = 4,
}

impl WorldTimeOverride {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Dawn,
        Self::Noon,
        Self::Golden,
        Self::Night,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Dawn => "Dawn (06:00)",
            Self::Noon => "Noon (12:00)",
            Self::Golden => "Golden (18:30)",
            Self::Night => "Night (23:00)",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Dawn,
            2 => Self::Noon,
            3 => Self::Golden,
            4 => Self::Night,
            _ => Self::Auto,
        }
    }
}

/// Iconic verified retail `1.0.2.1` Leonida / Vice City teleport presets in F10 `World`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldLocationPreset {
    #[default]
    OceanBeach = 0,
    ViceBeach = 1,
    DowntownViceCity = 2,
    VciaAirport = 3,
    VcOceanarium = 4,
    LeonidaKeys = 5,
    PortGellhorn = 6,
    MountKalaga = 7,
}

impl WorldLocationPreset {
    pub const ALL: [Self; 8] = [
        Self::OceanBeach,
        Self::ViceBeach,
        Self::DowntownViceCity,
        Self::VciaAirport,
        Self::VcOceanarium,
        Self::LeonidaKeys,
        Self::PortGellhorn,
        Self::MountKalaga,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OceanBeach => "Ocean Beach",
            Self::ViceBeach => "Vice Beach",
            Self::DowntownViceCity => "Downtown Vice City",
            Self::VciaAirport => "VCIA (Airport)",
            Self::VcOceanarium => "VC Oceanarium",
            Self::LeonidaKeys => "Leonida Keys",
            Self::PortGellhorn => "Port Gellhorn",
            Self::MountKalaga => "Mount Kalaga",
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::ViceBeach,
            2 => Self::DowntownViceCity,
            3 => Self::VciaAirport,
            4 => Self::VcOceanarium,
            5 => Self::LeonidaKeys,
            6 => Self::PortGellhorn,
            7 => Self::MountKalaga,
            _ => Self::OceanBeach,
        }
    }
}

/// Free-Cam movement speed multiplier presets selectable in F10 `World`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldFreeCamSpeed {
    Slow = 0,
    #[default]
    Normal = 1,
    Fast = 2,
    Turbo = 3,
}

impl WorldFreeCamSpeed {
    pub const ALL: [Self; 4] = [Self::Slow, Self::Normal, Self::Fast, Self::Turbo];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slow => "0.5x",
            Self::Normal => "1.0x",
            Self::Fast => "2.0x",
            Self::Turbo => "4.0x",
        }
    }

    pub const fn multiplier(self) -> f32 {
        match self {
            Self::Slow => 0.5,
            Self::Normal => 1.0,
            Self::Fast => 2.0,
            Self::Turbo => 4.0,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Slow,
            2 => Self::Fast,
            3 => Self::Turbo,
            _ => Self::Normal,
        }
    }
}

/// Free-Cam vertical field-of-view presets (degrees) selectable in F10 `World`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldFreeCamFov {
    Fov35 = 0,
    #[default]
    Fov50 = 1,
    Fov65 = 2,
    Fov80 = 3,
    Fov95 = 4,
}

impl WorldFreeCamFov {
    pub const ALL: [Self; 5] = [
        Self::Fov35,
        Self::Fov50,
        Self::Fov65,
        Self::Fov80,
        Self::Fov95,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fov35 => "35",
            Self::Fov50 => "50",
            Self::Fov65 => "65",
            Self::Fov80 => "80",
            Self::Fov95 => "95",
        }
    }

    pub const fn degrees(self) -> f32 {
        match self {
            Self::Fov35 => 35.0,
            Self::Fov50 => 50.0,
            Self::Fov65 => 65.0,
            Self::Fov80 => 80.0,
            Self::Fov95 => 95.0,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Fov35,
            1 => Self::Fov50,
            2 => Self::Fov65,
            3 => Self::Fov80,
            4 => Self::Fov95,
            _ => Self::Fov50,
        }
    }

    pub fn nearest(fov_deg: f32) -> Self {
        if !fov_deg.is_finite() {
            return Self::Fov50;
        }
        Self::ALL
            .into_iter()
            .min_by(|a, b| {
                (a.degrees() - fov_deg)
                    .abs()
                    .total_cmp(&(b.degrees() - fov_deg).abs())
            })
            .unwrap_or(Self::Fov50)
    }
}

/// Live World Tools status and toggle state displayed in the F10 `World` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldMenuSnapshot {
    pub status_line: String,
    pub weather: WorldWeatherOverride,
    pub time: WorldTimeOverride,
    pub freeze_time: bool,
    pub clean_hud: bool,
    pub freecam: bool,
    pub freecam_speed: WorldFreeCamSpeed,
    pub freecam_fov: WorldFreeCamFov,
    pub location: WorldLocationPreset,
    pub script_vm_ready: bool,
}

/// Runtime callbacks wired by `apps/larp::world_tools` for both Singleplayer and Co-op.
#[derive(Clone, Copy)]
pub struct WorldMenuHooks {
    pub snapshot: fn() -> WorldMenuSnapshot,
    pub set_weather: fn(WorldWeatherOverride) -> String,
    pub set_time: fn(WorldTimeOverride) -> String,
    pub set_freeze_time: fn(bool) -> String,
    pub set_clean_hud: fn(bool) -> String,
    pub set_freecam: fn(bool) -> String,
    pub set_freecam_speed: fn(WorldFreeCamSpeed) -> String,
    pub set_freecam_fov: fn(WorldFreeCamFov) -> String,
    pub take_screenshot: fn() -> String,
    pub teleport_waypoint: fn() -> String,
    pub teleport_location: fn(WorldLocationPreset) -> String,
    pub repair_vehicle: fn() -> String,
    pub clear_wanted: fn() -> String,
}

static WORLD_MENU: Mutex<Option<WorldMenuHooks>> = Mutex::new(None);

/// Exposes the live `World` tab inside the F10 menu.
pub fn register_world_menu(hooks: WorldMenuHooks) {
    *WORLD_MENU.lock().unwrap_or_else(|e| e.into_inner()) = Some(hooks);
}

/// Removes the `World` tab from the F10 menu on shutdown.
pub fn unregister_world_menu() {
    *WORLD_MENU.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(crate) fn world_menu() -> Option<WorldMenuHooks> {
    *WORLD_MENU.lock().unwrap_or_else(|e| e.into_inner())
}

/// Clean HUD live hotkey label (F11: conflict-free; F5-F10 are all taken).
pub const CLEAN_HUD_HOTKEY_LABEL: &str = "F11";

/// Lossless screenshot live hotkey label (`F12`, verified conflict-free).
pub const SCREENSHOT_HOTKEY_LABEL: &str = larp_gpu::screenshot::HOTKEY_LABEL;

/// Triggers a lossless full-resolution PNG screenshot on the next present
/// (captured strictly before Absinth's F9/F10/Co-op/Toast overlays are drawn).
pub fn trigger_screenshot_hotkey() {
    larp_gpu::screenshot::request();
}

/// Toggles Clean HUD via the live hotkey (`F11`), displays a brief 1.5s toast
/// that vanishes cleanly before screenshots, and refreshes F10 if open.
pub fn toggle_clean_hud_hotkey() -> bool {
    let hidden = larp_gpu::overlay::toggle_clean_hud();
    if let Some(hooks) = world_menu() {
        let _ = (hooks.set_clean_hud)(hidden);
    }
    larp_gpu::overlay::show_clean_hud_toast(hidden, CLEAN_HUD_HOTKEY_LABEL);
    if let Some(s) = state().as_mut() {
        menu::refresh_if_open(s);
    }
    hidden
}

fn perf_loc_env() -> Option<(String, larp_gpu::overlay::LocationMode)> {
    let text = std::env::var("LARP_PERF_OVERLAY_LOC").ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    match larp_gpu::overlay::LocationMode::parse(trimmed) {
        Some(mode) => Some((trimmed.to_owned(), mode)),
        None => {
            tracing::warn!(
                "settings: LARP_PERF_OVERLAY_LOC={trimmed} is not a valid mode (off, district, coords), not used"
            );
            None
        }
    }
}

fn parse_perf_loc_from_file(path: &Path, file: &file::File) -> Option<larp_gpu::overlay::LocationMode> {
    let mut found = None;
    for e in file.entries() {
        if e.key != "perf_overlay_loc" {
            continue;
        }
        if e.value.eq_ignore_ascii_case("default") {
            found = None;
            continue;
        }
        match larp_gpu::overlay::LocationMode::parse(e.value) {
            Some(mode) => found = Some(mode),
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of perf_overlay_loc (default, off, district, coords), ignored",
                path.display(),
                e.line,
                e.value
            ),
        }
    }
    found
}

fn load_file(path: PathBuf) {
    let text = match read_settings(&path) {
        Ok(Some(text)) => text,
        Ok(None) => {
            let text = file::default_text();
            match save(&path, None, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    let file = file::File::parse(&text);
    let opts = options(&path, &file);
    let perf_loc_wanted = parse_perf_loc_from_file(&path, &file);
    let perf_loc_env = perf_loc_env();
    larp_gpu::overlay::ask_panel_loc(
        perf_loc_env
            .as_ref()
            .map(|(_, m)| *m)
            .or(perf_loc_wanted)
            .unwrap_or(larp_gpu::overlay::LocationMode::Off),
    );
    for o in &opts {
        ours(o.def.target, o.written());
        if o.def.key == "frame_rate" {
            larp_gpu::frame::configure_fps(o.written().map(|v| v.round() as u32));
        }
    }
    install(path, file, opts, perf_loc_wanted, perf_loc_env);
}

/// The last valid file choice wins, with environment overrides taking
/// precedence through `Opt::written` on both startup paths.
fn options(path: &Path, file: &file::File) -> Vec<Opt> {
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    let mut explicit_display_sync = false;
    let mut legacy_vsync: Option<bool> = None;
    for e in file.entries() {
        if e.key == "perf_overlay_loc" {
            continue;
        }
        if e.key == "vsync" {
            match e.value.trim().to_ascii_lowercase().as_str() {
                "1" | "on" | "true" | "yes" => legacy_vsync = Some(true),
                "0" | "off" | "false" | "no" | "default" => legacy_vsync = Some(false),
                _ => tracing::warn!(
                    "settings: {} line {}: `{}` is not a value of legacy vsync (off, on), ignored",
                    path.display(),
                    e.line,
                    e.value
                ),
            }
            continue;
        }
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        if o.def.at_launch() {
            // Not read from the file; `default` there asks for nothing.
            if !e.value.eq_ignore_ascii_case("default") {
                tracing::warn!(
                    "settings: {} line {}: {} is given at the launch ({}), not in this file; ignored",
                    path.display(),
                    e.line,
                    e.key,
                    o.def.env.unwrap_or_default()
                );
            }
            continue;
        }
        match parse(o.def, e.value) {
            Some(pick) => {
                o.wanted = pick;
                if o.def.target == Target::DisplaySync {
                    explicit_display_sync = true;
                }
            }
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    if !explicit_display_sync
        && legacy_vsync == Some(true)
        && let Some(o) = opts.iter_mut().find(|o| o.def.target == Target::DisplaySync)
    {
        o.wanted = parse(o.def, "vsync").flatten();
    }
    for o in &mut opts {
        o.running = o.wanted;
    }
    opts
}

fn install(
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    perf_loc_wanted: Option<larp_gpu::overlay::LocationMode>,
    perf_loc_env: Option<(String, larp_gpu::overlay::LocationMode)>,
) {
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.env_name().unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.iter().filter(|o| !o.def.at_launch()).count(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        let given = match &o.env {
            Some((_, v)) => format!("{} from {}", o.number(*v), o.env_name().unwrap_or_default()),
            None => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    *state() = Some(State {
        path,
        file,
        opts,
        perf_loc_wanted,
        perf_loc_env,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
    });
}

/// The output size this run asks for (the environment's); `None` where the
/// title keeps its own saved one. Known from [`load`] on.
pub fn output_size() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    let o = s.opts.iter().find(|o| matches!(o.def.target, Target::OutputSize { .. }))?;
    o.env.as_ref().map(|(_, v)| size_of(*v))
}

/// Whether this run keeps one of the title's screen effects (the variable's value, else the
/// file's at the start; kept at default and before the settings are loaded): for
/// `apps/larp`'s patch before the title runs.
pub fn screen_effect_kept(effect: ScreenEffect) -> bool {
    let guard = state();
    let Some(s) = guard.as_ref() else { return true };
    s.opts
        .iter()
        .find(|o| o.def.target == Target::ScreenEffect(effect))
        .and_then(Opt::written)
        .is_none_or(|v| v >= 0.5)
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        larp_gpu::on_report(count::report);
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use larp_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalerScale
            | Target::Reflex
            | Target::FrameWarp
            | Target::Upscaler
            | Target::Sharpening
            | Target::Sharpener
            | Target::RayReconstruction
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::FirstPersonFov
            | Target::ScreenEffect(_)
            | Target::LensFlares
            | Target::DisplayMode
            | Target::DisplaySync
            | Target::Hdr
            | Target::HdrPaperWhite
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::PanelScale
            | Target::PanelPos
            | Target::PanelOpacity
            | Target::WeatherSeasons
            | Target::RainChance
            | Target::RainFix
            | Target::RainLength
            | Target::Hurricanes
            | Target::DayLength
            | Target::NightLength
            | Target::Fog
            | Target::Clouds
            | Target::WetSeasonRain
            | Target::SeasonDays
            | Target::ShuffleSeason
            | Target::WeatherPreview => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
            }
            Target::UpscalerScale
            | Target::Reflex
            | Target::FrameWarp
            | Target::Upscaler
            | Target::Sharpening
            | Target::Sharpener
            | Target::RayReconstruction
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::FirstPersonFov
            | Target::ScreenEffect(_)
            | Target::LensFlares
            | Target::DisplayMode
            | Target::DisplaySync
            | Target::Hdr
            | Target::HdrPaperWhite
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::PanelScale
            | Target::PanelPos
            | Target::PanelOpacity
            | Target::WeatherSeasons
            | Target::RainChance
            | Target::RainFix
            | Target::RainLength
            | Target::Hurricanes
            | Target::DayLength
            | Target::NightLength
            | Target::Fog
            | Target::Clouds
            | Target::WetSeasonRain
            | Target::SeasonDays
            | Target::ShuffleSeason
            | Target::WeatherPreview => {}
        }
    }
}

fn is_draw_scale_controlled(key: &str) -> bool {
    matches!(key, "lod_scale" | "grass_lod" | "small_cull_threshold")
}

fn draw_scale_value(opts: &[Opt]) -> Option<f64> {
    opts.iter()
        .find(|o| o.def.target == Target::DrawScale)
        .and_then(Opt::written)
}

/// Scales un-overridden draw-distance fields (`lod_scale`, `grass_lod`,
/// and inverse `small_cull_threshold` for `< 1.0`) from their captured base `o.title`,
/// or restores `o.title` when `scale` is `None`.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn apply_draw_scale(block: *mut u8, opts: &[Opt], scale: Option<f64>) {
    for o in opts {
        if !is_draw_scale_controlled(o.def.key) || o.written().is_some() {
            continue;
        }
        let Some(base) = o.title else {
            continue;
        };
        let val = match scale {
            None => base,
            Some(s) => match o.def.key {
                "lod_scale" => {
                    if base > 0.0 {
                        (base * s).clamp(0.15, 4.0)
                    } else {
                        base
                    }
                }
                "grass_lod" => {
                    if base > 0.0 {
                        (base * s).clamp(0.10, 4.0)
                    } else {
                        base
                    }
                }
                "small_cull_threshold" => {
                    if s < 1.0 {
                        if base > 0.0 {
                            (base / s).min(4.0)
                        } else {
                            ((1.0 - s) * 2.5).clamp(0.0, 4.0)
                        }
                    } else {
                        base
                    }
                }
                _ => base,
            },
        };
        // SAFETY: `o.def.target` is a valid `Target::Field` within `BLOCK_SIZE` bytes of `block`.
        unsafe { put(block, o.def.target, val) };
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    // Vibration & Haptics Strength, confirmed at all 11 positions in
    // 1.0.2.1. The title copies this u32 at +0x1d708fe. Observe it even
    // when no launcher settings override is active.
    // SAFETY: block is BLOCK_SIZE bytes and contains this field at +0x230.
    let strength = unsafe { block.add(0x230).cast::<u32>().read_unaligned() };
    crate::modules::gameinput::set_feedback_strength(strength);
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let step_given = HDR_STEP.is_given();
    let draw_scale = draw_scale_value(&s.opts);
    let mut ours = Vec::new();
    for o in &mut s.opts {
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        match o.written() {
            None => {
                if first
                    || o.title.is_none()
                    || !(draw_scale.is_some() && is_draw_scale_controlled(o.def.key))
                        && !(step_given && o.def.key == "hdr_black_level")
                {
                    o.title = Some(was);
                }
            }
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("LARP_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (LARP_FRAME_RATE)"
                    );
                }
            }
        }
    }
    if let Some(scale) = draw_scale {
        // SAFETY: `block` is writable (`BLOCK_SIZE` bytes) per caller contract.
        unsafe { apply_draw_scale(block, &s.opts, Some(scale)) };
        if first {
            ours.push(format!("draw_scale {}%", (scale * 100.0).round() as u32));
        }
    }
    // SAFETY: the caller's block, writable.
    unsafe { ui_layout(block, first) };
    if let Some(to) = HDR_STEP.on_apply() {
        // The apply of the step: our own black level, if set, would undo it.
        if let Some(at) = black_level_at() {
            // SAFETY: the caller's block, writable; a field of the table.
            unsafe { write(block, at, Kind::U32, f64::from(to)) };
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// The output this run's first settings apply made current.
struct RunOutput {
    /// The size the title makes its targets at, once (`(0, 0)` before it).
    size: (u32, u32),
    /// Whether that is the listed size put in place of one the title does
    /// not list ([`settle_output`]): kept so at every apply.
    fell_back: bool,
}

static RUN_OUTPUT: std::sync::Mutex<RunOutput> = std::sync::Mutex::new(RunOutput {
    size: (0, 0),
    fell_back: false,
});

/// The run's output size in `block` (its width and height at `at`): read at
/// the first apply into `run`. A size the title does not list (16:10: asked
/// for, or saved from a run that had `larp-ultrawide`'s any-resolution
/// patches) without such patches in (`patched`, asked then: none asked
/// for, or they declined) would leave the title on one of its own modes
/// while the budget was sized for this one, so the listed size inside it
/// takes its place; the budget follows (`ON_OUTPUT`). That stays so at every
/// later apply, which would otherwise put the environment's size back
/// (`applying`) for the next frame reset to build its targets at.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn settle_output(
    block: *mut u8,
    (width_at, height_at): (usize, usize),
    first: bool,
    run: &mut RunOutput,
    patched: impl FnOnce() -> bool,
) {
    // SAFETY: inside the block (the table), by the caller.
    unsafe {
        if first {
            run.size = (
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            );
            let (w, h) = run.size;
            if w != 0 && h != 0 && !larp_game::settings::title_lists(w, h) && !patched() {
                let (lw, lh) = listed_within(w, h);
                println!(
                    "ui layout      output {w}x{h} is not one of the title's sizes and no any-resolution patches are in (see the uw: lines): {lw}x{lh}"
                );
                run.size = (lw, lh);
                run.fell_back = true;
            }
        }
        if run.fell_back {
            write(block, width_at, Kind::U32, f64::from(run.size.0));
            write(block, height_at, Kind::U32, f64::from(run.size.1));
        }
    }
}

/// Called once with the run's output size at the first settings apply,
/// before the title makes its back buffers ([`on_output`]).
static ON_OUTPUT: std::sync::OnceLock<Box<dyn Fn(u32, u32) + Send + Sync>> = std::sync::OnceLock::new();

/// `f` is called once with the run's output size, at the title's first
/// settings apply: the size whichever way it was chosen (the environment,
/// or the title's own saved one), for what must be sized from it
/// before the title makes its back buffers (`apps/larp` hooks'
/// `backbuffer_budget`).
pub fn on_output(f: impl Fn(u32, u32) + Send + Sync + 'static) {
    let _ = ON_OUTPUT.set(Box::new(f));
}

/// Whether `larp-ultrawide`'s any-resolution patches are in the title this
/// run (`apps/larp` mods, before the title starts, give the question;
/// [`ui_layout`] asks it once, at the first settings apply): only then does
/// the title take an output size it does not list.
static ANY_SIZE: std::sync::OnceLock<Box<dyn Fn() -> bool + Send + Sync>> =
    std::sync::OnceLock::new();

/// Gives [`ANY_SIZE`]'s question: `patched` answers whether the
/// any-resolution patches are in, and from then on that they stay as they
/// are (`larp_ultrawide::settle`).
pub fn any_size_patches(patched: impl Fn() -> bool + Send + Sync + 'static) {
    let _ = ANY_SIZE.set(Box::new(patched));
}

fn any_size() -> bool {
    ANY_SIZE.get().is_some_and(|patched| patched())
}

static ANY_SIZE_UI: std::sync::OnceLock<Box<dyn Fn() -> Option<(u32, u32)> + Send + Sync>> =
    std::sync::OnceLock::new();

/// Supplies the ultrawide UI plane size (`started.ui`) when `larp-ultrawide`
/// patches are active, so `ui_layout` aligns `uiResolution` (`0xA9438EC/F0`)
/// even with `LARP_ULTRAWIDE=1` / `uw-options.ini` `hud_scale != 1.0`.
pub fn any_size_ui(ui: impl Fn() -> Option<(u32, u32)> + Send + Sync + 'static) {
    let _ = ANY_SIZE_UI.set(Box::new(ui));
}

fn any_size_ui_size() -> Option<(u32, u32)> {
    ANY_SIZE_UI.get().and_then(|ui| ui())
}

/// Writes `uiOverlay` (`+0x638`) and `uiResolution` (`+0x63C/+0x640`) into `block`.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn write_ui_layout(
    block: *mut u8,
    run: (u32, u32),
    any_size: bool,
    custom_ui: Option<(u32, u32)>,
) {
    // SAFETY: inside the block (the table), by the caller.
    unsafe {
        match run {
            (0, _) | (_, 0) => {}
            (3840, 2160) => write(block, 0x638, Kind::Bool, 0.0),
            (w, h) => {
                let (ui_w, ui_h) = if any_size {
                    custom_ui.unwrap_or_else(|| larp_game::settings::ui_plane(w, h))
                } else {
                    (3840, 2160)
                };
                write(block, 0x638, Kind::Bool, 1.0);
                write(block, 0x63C, Kind::U32, f64::from(ui_w));
                write(block, 0x640, Kind::U32, f64::from(ui_h));
            }
        }
    }
}

/// The largest of the title's own sizes inside `w` x `h` (the smallest of
/// them when none fits).
fn listed_within(w: u32, h: u32) -> (u32, u32) {
    larp_game::settings::TITLE_SIZES
        .iter()
        .copied()
        .filter(|&(lw, lh)| lw <= w && lh <= h)
        .max_by_key(|&(lw, lh)| u64::from(lw) * u64::from(lh))
        .unwrap_or((1280, 720))
}

/// Retail b99f876b: the UI plane (the video settings' `uiOverlay` +0x638 and
/// `uiResolution` +0x63C, +0x640). With it on, the title makes a second set
/// of back buffers at that size, draws its interface into it and hands both
/// planes over (`larp_gpu` planes stretches each over the window). With an
/// output other than 4K it is on at 4K, as the back-buffer budget sized for
/// that output expects (`apps/larp` hooks' `backbuffer_budget`), also for a
/// size the title does not list (16:10): `larp-ultrawide` reads this layer's
/// detour of the settings apply as a fork that forces 3840x2160 here, and
/// maps its UI from that size; at 4K it is
/// off, as the stock budget expects (a flag the title saved from a run at
/// another size would otherwise stay on). The size is the run's, from its
/// first apply: the title makes its back buffers once.
///
/// # Safety
/// `block` must be the title's settings block, writable.
unsafe fn ui_layout(block: *mut u8, first: bool) {
    let Some((width_at, height_at)) = SETTINGS.iter().find_map(|d| match d.target {
        Target::OutputSize { width_at, height_at } => Some((width_at, height_at)),
        _ => None,
    }) else {
        return;
    };
    let mut guard = RUN_OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: inside the block (the table), by the caller.
    unsafe {
        settle_output(block, (width_at, height_at), first, &mut guard, any_size);
        let run = &guard.size;
        if first {
            println!(
                "ui layout      output {}x{}; the title's UI plane as it came: on {}, {}x{}",
                run.0,
                run.1,
                read(block, 0x638, Kind::Bool),
                read(block, 0x63C, Kind::U32),
                read(block, 0x640, Kind::U32)
            );
            if let Some(f) = ON_OUTPUT.get() {
                f(run.0, run.1);
            }
        }
        write_ui_layout(block, *run, any_size(), any_size_ui_size());
    }
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`larp_game::settings::When::Reset`).
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    if !HDR_STEP.is_done() {
        // SAFETY: the caller's.
        unsafe { hdr_step(manager) };
    }
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    let mut live_frame_rate = None;
    let mut recalc_draw_scale = false;
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        if o.def.key == "frame_rate" {
            live_frame_rate = Some((o.written(), o.title));
        }
        if o.def.target == Target::DrawScale {
            recalc_draw_scale = true;
            given.push(format!(
                "draw_scale={}",
                pick.map_or("default", |i| o.def.choices[i].text)
            ));
        } else if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
            if is_draw_scale_controlled(o.def.key) && pick.is_none() {
                recalc_draw_scale = true;
            }
        }
    }
    if recalc_draw_scale {
        let scale = draw_scale_value(&s.opts);
        // SAFETY: our copy, BLOCK_SIZE bytes.
        unsafe { apply_draw_scale(block, &s.opts, scale) };
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    // Clearing the cap also clears the clock override when the title has
    // supplied no value to write back to its settings block.
    if let Some((configured, title)) = live_frame_rate {
        if let Some(fps) = configured {
            larp_gpu::frame::apply_live_fps(Some(fps.round() as u32));
        } else {
            larp_gpu::frame::restore_title_fps(title.map(|v| v.round() as u32));
        }
    }
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    #[cfg(feature = "diagnostics")]
    count::given(changed & 1 != 0);
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// Where the one-frame step of the title's HDR black level stands
/// ([`hdr_step`]).
struct HdrStep {
    stage: AtomicU8,
    /// The black level the step went from.
    from: AtomicU32,
}

/// For the world to draw.
const STEP_WAITING: u8 = 0;
/// Given with the level one step off; [`applying`] keeps the step.
const STEP_GIVEN: u8 = 1;
/// Applied; the level goes back at the next frame.
const STEP_BACK: u8 = 2;
const STEP_DONE: u8 = 3;

static HDR_STEP: HdrStep = HdrStep::new();

#[derive(Clone, Copy)]
struct HdrStepInput {
    world_drawn: bool,
    hdr_active: bool,
    busy: bool,
    any_queued: bool,
    black_level_queued: bool,
}

impl HdrStep {
    const fn new() -> Self {
        Self {
            stage: AtomicU8::new(STEP_WAITING),
            from: AtomicU32::new(0),
        }
    }

    fn is_done(&self) -> bool {
        self.stage.load(Ordering::Acquire) == STEP_DONE
    }

    fn is_given(&self) -> bool {
        self.stage.load(Ordering::Acquire) == STEP_GIVEN
    }

    fn cancel(&self) {
        self.stage.store(STEP_DONE, Ordering::Release);
    }

    fn on_apply(&self) -> Option<u32> {
        if self.stage.load(Ordering::Acquire) == STEP_GIVEN {
            let to = stepped(self.from.load(Ordering::Relaxed));
            self.stage.store(STEP_BACK, Ordering::Release);
            Some(to)
        } else {
            None
        }
    }

    /// Decides whether to issue the one-frame HDR black-level step or restore,
    /// returning `(current_level, next_level, is_first_step)` when `set()`
    /// should be called.
    fn plan(
        &self,
        input: HdrStepInput,
        read_level: impl FnOnce() -> u32,
    ) -> Option<(u32, u32, bool)> {
        let stage = self.stage.load(Ordering::Acquire);
        if stage == STEP_DONE || (stage == STEP_WAITING && !input.world_drawn) {
            return None;
        }
        if stage == STEP_WAITING && !input.hdr_active {
            self.stage.store(STEP_DONE, Ordering::Release);
            return None;
        }
        if input.busy {
            return None;
        }
        match stage {
            STEP_GIVEN => {
                // Pending/restart flags cleared without an apply firing; cancel
                // so a later unrelated apply cannot inject a stale stepped value.
                self.stage.store(STEP_DONE, Ordering::Release);
                tracing::debug!("settings: HDR startup step did not fire an apply; cancelling");
                None
            }
            STEP_WAITING => {
                if input.any_queued {
                    return None;
                }
                let level = read_level();
                let to = stepped(level);
                self.from.store(level, Ordering::Relaxed);
                self.stage.store(STEP_GIVEN, Ordering::Release);
                Some((level, to, true))
            }
            STEP_BACK => {
                self.stage.store(STEP_DONE, Ordering::Release);
                if input.black_level_queued {
                    // A live F10 edit to `hdr_black_level` is queued right behind us;
                    // yield to it rather than restoring the previous value.
                    return None;
                }
                let level = read_level();
                let from = self.from.load(Ordering::Relaxed);
                if level != stepped(from) {
                    // The title's block was already changed away from our stepped value
                    // (e.g. a live edit in the game's own menu); preserve the new value.
                    return None;
                }
                Some((level, from, false))
            }
            _ => None,
        }
    }
}

/// At some starts the title's HDR picture does not follow its HDR
/// settings until one of them changes, in its menu or ours (upstream PR #1287).
/// Once the world has drawn continuously for two seconds, the black level goes
/// one step off for a frame and back, kept off at the apply ([`applying`]).
///
/// # Safety
/// As [`asking`].
unsafe fn hdr_step(manager: usize) {
    let stage = HDR_STEP.stage.load(Ordering::Acquire);
    if stage == STEP_DONE || (stage == STEP_WAITING && !world_drawn()) {
        return;
    }
    let Some(at) = black_level_at() else {
        HDR_STEP.cancel();
        return;
    };
    let hdr_active = larp_gpu::hdr::hdr_active();
    if stage == STEP_WAITING && !hdr_active {
        HDR_STEP.cancel();
        return;
    }
    let (m, black_level_queued) = {
        let guard = state();
        let Some(s) = guard.as_ref() else { return };
        let Some(m) = s.manager else { return };
        let queued = s
            .opts
            .iter()
            .any(|o| o.def.key == "hdr_black_level" && o.queued.is_some());
        (m, queued)
    };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    let input = HdrStepInput {
        world_drawn: true,
        hdr_active,
        busy,
        any_queued: QUEUED.load(Ordering::Acquire),
        black_level_queued,
    };
    let Some((level, to, first_step)) = HDR_STEP.plan(input, || {
        // SAFETY: the manager's current block, BLOCK_SIZE bytes, as in `asking`.
        unsafe { read((manager + m.current_at) as *const u8, at, Kind::U32) as u32 }
    }) else {
        return;
    };
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes, as in `asking`.
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE);
        write(block, at, Kind::U32, f64::from(to));
    }
    // SAFETY: as in `asking`.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    if changed & 1 == 0 {
        // Nothing pending, so no apply comes.
        HDR_STEP.cancel();
    }
    println!(
        "settings       the title's HDR picture: black level {level} -> {to} {}{}",
        if first_step {
            "for a frame, so the picture takes its HDR settings"
        } else {
            "(back)"
        },
        if changed & 1 != 0 { "" } else { "; it took no change" }
    );
    drop(copy);
}

/// The black level one step off, within 0 to 100.
fn stepped(level: u32) -> u32 {
    if level < 100 { level + 1 } else { level - 1 }
}

/// Where the title's settings block holds its HDR black level.
fn black_level_at() -> Option<usize> {
    SETTINGS
        .iter()
        .find(|s| s.key == "hdr_black_level")
        .and_then(|s| match s.target {
            Target::Field { at, .. } => Some(at),
            _ => None,
        })
}

/// Whether the title has drawn its world for two seconds without a break.
fn world_drawn() -> bool {
    larp_gpu::world_drawn_for().is_some_and(|t| t >= std::time::Duration::from_secs(2))
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_ui_brightness_changes_live_and_respects_both_override_names() {
        use larp_gpu::hdr::{paper_white, paper_white_env};
        use std::fs;

        const CHILD: &str = "LARP_TEST_HDR_UI";
        const KEY: &str = "LARP_HDR_PAPER_WHITE";
        const LEGACY: &str = "DARNER_HDR_PAPER_WHITE";
        // The menu and the environment cache are process-wide.
        let Ok(case) = std::env::var(CHILD) else {
            for case in ["edit", KEY, LEGACY] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .env_remove(KEY)
                    .env_remove(LEGACY);
                if case != "edit" {
                    cmd.env(LEGACY, "250.5");
                }
                if case == KEY {
                    cmd.env(KEY, "900");
                }
                let out = cmd.output().unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && stdout.contains("1 passed;"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            }
            return;
        };
        let def = SETTINGS.iter().find(|s| s.target == Target::HdrPaperWhite).unwrap();
        assert_eq!(parse(def, "default"), Some(None));
        assert_eq!(parse(def, "999"), None);
        assert!(file::default_text().contains("hdr_paper_white = default\n"));
        let path = std::env::temp_dir().join(format!("larp-hdr-ui-{}.ini", std::process::id()));
        let text = "[picture]\nhdr = off\nhdr_paper_white = 180\n";
        fs::write(&path, text).unwrap();
        load(path.clone());
        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row = SETTINGS.iter()
            .filter(|s| s.page == def.page && !s.at_launch() && !s.ini_only())
            .position(|s| s.target == def.target)
            .unwrap();
        press(TOGGLE);
        for _ in 0..row {
            press(DOWN);
        }
        if case == "edit" {
            assert_eq!(paper_white(), 180.0);
            for (label, nits) in [("203", 203.0), ("250", 250.0), ("300", 300.0), ("350", 350.0),
                                  ("400", 400.0), ("450", 450.0), ("500", 500.0), ("default", 150.0)] {
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(paper_white(), nits);
                assert_eq!(fs::read_to_string(&path).unwrap(), text.replace("180", label));
                assert!(!QUEUED.load(Ordering::Acquire));
            }
        } else {
            let expected = if case == KEY { 500.0 } else { 250.5 };
            assert_eq!(paper_white_env(), Some((case.as_str(), expected)));
            assert_eq!(env_name(def), Some(case.as_str()));
            press(CONFIRM);
            press(RIGHT);
            press(CONFIRM);
            assert_eq!(paper_white(), expected);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        press(TOGGLE);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn ui_layout_aligns_ultrawide_ui_resolution_and_preserves_16_9() {
        let mut block = vec![0u8; BLOCK_SIZE];
        let b = block.as_mut_ptr();
        let read_ui = |b: *const u8| unsafe {
            (
                read(b, 0x638, Kind::Bool) != 0.0,
                read(b, 0x63C, Kind::U32) as u32,
                read(b, 0x640, Kind::U32) as u32,
            )
        };

        // 3440x1440 with any_size = true -> (5160, 2160)
        unsafe { write_ui_layout(b, (3440, 1440), true, None) };
        assert_eq!(read_ui(b), (true, 5160, 2160));

        // Custom started.ui (e.g. uw-options.ini hud_scale != 1.0) overrides fallback
        unsafe { write_ui_layout(b, (3440, 1440), true, Some((4644, 1944))) };
        assert_eq!(read_ui(b), (true, 4644, 1944));

        // 2560x1440 keeps (3840, 2160) with uiOverlay = 1
        unsafe { write_ui_layout(b, (2560, 1440), false, None) };
        assert_eq!(read_ui(b), (true, 3840, 2160));
        unsafe { write_ui_layout(b, (2560, 1440), true, None) };
        assert_eq!(read_ui(b), (true, 3840, 2160));

        // 3840x2160 sets uiOverlay = 0 (false)
        unsafe { write_ui_layout(b, (3840, 2160), false, None) };
        assert_eq!(unsafe { read(b, 0x638, Kind::Bool) }, 0.0);
        unsafe { write_ui_layout(b, (3840, 2160), true, None) };
        assert_eq!(unsafe { read(b, 0x638, Kind::Bool) }, 0.0);

        // End-to-end ui_layout check with process-wide ANY_SIZE / ANY_SIZE_UI OnceLocks
        const CHILD: &str = "LARP_TEST_UI_LAYOUT";
        let Ok(case) = std::env::var(CHILD) else {
            for case in ["uw_default", "uw_custom", "qhd", "uhd"] {
                let out = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed;"),
                    "{case}: {stdout}{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            return;
        };

        let (width_at, height_at) = SETTINGS
            .iter()
            .find_map(|d| match d.target {
                Target::OutputSize { width_at, height_at } => Some((width_at, height_at)),
                _ => None,
            })
            .unwrap();
        let mut block = vec![0u8; BLOCK_SIZE];
        let b = block.as_mut_ptr();
        let set_output = |b: *mut u8, (w, h): (u32, u32)| unsafe {
            write(b, width_at, Kind::U32, f64::from(w));
            write(b, height_at, Kind::U32, f64::from(h));
        };
        match case.as_str() {
            "uw_default" => {
                any_size_patches(|| true);
                set_output(b, (3440, 1440));
                unsafe { ui_layout(b, true) };
                assert_eq!(read_ui(b), (true, 5160, 2160));
            }
            "uw_custom" => {
                any_size_patches(|| true);
                any_size_ui(|| Some((4644, 1944)));
                set_output(b, (3440, 1440));
                unsafe { ui_layout(b, true) };
                assert_eq!(read_ui(b), (true, 4644, 1944));
            }
            "qhd" => {
                set_output(b, (2560, 1440));
                unsafe { ui_layout(b, true) };
                assert_eq!(read_ui(b), (true, 3840, 2160));
            }
            "uhd" => {
                unsafe { write(b, 0x638, Kind::Bool, 1.0) };
                set_output(b, (3840, 2160));
                unsafe { ui_layout(b, true) };
                assert_eq!(unsafe { read(b, 0x638, Kind::Bool) }, 0.0);
            }
            other => panic!("unexpected case {other}"),
        }
    }

    #[test]
    fn frame_rate_uses_the_effective_setting_and_keeps_the_title_default_separate() {
        let file = file::File::parse("[picture]\nframe_rate = 30\nframe_rate = 40\nframe_rate = 45\n");
        let mut opts = options(Path::new("settings.ini"), &file);
        let rate = opts.iter_mut().find(|o| o.def.key == "frame_rate").unwrap();
        rate.env = None;
        assert_eq!(rate.written(), Some(40.0));
        rate.env = Some(("60".to_owned(), 60.0));
        assert_eq!(rate.written(), Some(60.0));
        rate.env = Some(("40".to_owned(), 40.0));
        rate.running = parse(rate.def, "30").unwrap();
        assert_eq!(rate.written(), Some(40.0));
        rate.env = None;
        rate.title = Some(40.0);
        rate.running = parse(rate.def, "default").unwrap();
        assert_eq!(rate.written(), None);
        assert_eq!(rate.title, Some(40.0));
    }

    #[test]
    fn offline_screen_effects_use_the_runtime_file_and_override_precedence() {
        let file = file::File::parse(
            "[picture]\nvignette = on\nvignette = OFF\nvignette = typo\nheat_haze = off\nheat_haze = default\n",
        );
        let mut opts = options(Path::new("settings.ini"), &file);
        let vignette = opts.iter_mut().find(|o| o.def.key == "vignette").unwrap();
        vignette.env = None;
        assert_eq!(vignette.written(), Some(0.0));
        vignette.env = Some(("on".to_owned(), 1.0));
        assert_eq!(vignette.written(), Some(1.0));
        let haze = opts.iter_mut().find(|o| o.def.key == "heat_haze").unwrap();
        haze.env = None;
        assert_eq!(haze.written(), None);
    }

    #[test]
    fn panel_scale_env_takes_a_percent_or_a_factor_within_bounds() {
        let def = SETTINGS.iter().find(|d| d.target == Target::PanelScale).unwrap();
        assert_eq!(parse(def, "50%"), None);
        assert_eq!(parse(def, "default"), Some(None));
        assert!(file::default_text().contains("panel_scale = default\n"));
        for (text, factor) in [
            ("120", 1.2), ("120%", 1.2), ("1.2", 1.2), (" 75 % ", 0.75),
            ("0.75", 0.75), ("200", 2.0), ("2", 2.0), ("200%", 2.0),
        ] {
            assert_eq!(parse_panel_scale_env(text), Some(factor), "{text}");
        }
        for text in ["50", "74.99%", "200.01", "0.5", "3", "1.2%", "big", "", "NaN", "inf"] {
            assert_eq!(parse_panel_scale_env(text), None, "{text}");
        }
    }

    #[test]
    fn panel_scale_menu_saves_resets_and_respects_the_environment() {
        use larp_gpu::overlay::panel_scale;
        use std::fs;

        // Isolate the menu state and environment from concurrent settings tests.
        const CHILD: &str = "LARP_TEST_PANEL_SCALE";
        let Ok(case) = std::env::var(CHILD) else {
            for value in ["50", "1.236"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, value)
                    .env("LARP_PANEL_SCALE", value)
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        let path = std::env::temp_dir().join(format!("larp-panel-{}.ini", std::process::id()));
        let text = "[picture]\nfirst_person_fov = 91\npanel_scale = 75%\n";
        fs::write(&path, text).unwrap();
        load(path.clone());
        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row = SETTINGS.iter()
            .filter(|s| s.page == larp_game::settings::Page::Picture && !s.at_launch() && !s.ini_only())
            .position(|s| s.target == Target::PanelScale)
            .unwrap();
        press(TOGGLE);
        for _ in 0..row {
            press(DOWN);
        }
        if case == "50" {
            // An invalid override leaves the saved choice editable.
            assert_eq!(panel_scale(), 75);
            for (label, percent) in [
                ("100%", 100), ("125%", 125), ("150%", 150), ("200%", 200), ("default", 100), ("75%", 75),
            ] {
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(panel_scale(), percent);
                assert_eq!(fs::read_to_string(&path).unwrap(), text.replace("75%", label));
                assert!(!QUEUED.load(Ordering::Acquire));
            }
        } else {
            assert_eq!(panel_scale(), 124);
            press(CONFIRM);
            press(RIGHT);
            press(CONFIRM);
            assert_eq!(panel_scale(), 124);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        press(TOGGLE);
        assert_eq!(first_person_fov(), Some(91.0));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn panel_pos_and_opacity_roundtrip_legacy_ini_and_respect_env() {
        use larp_gpu::overlay::{CornerPos, DEFAULT_PANEL_OPACITY, panel_opacity, panel_pos};
        use std::fs;

        // Isolate global settings/overlay state and env vars in child processes.
        const CHILD: &str = "LARP_TEST_PANEL_POS_OPACITY";
        let Ok(case) = std::env::var(CHILD) else {
            for (case, pos_env, op_env) in [
                ("legacy_and_menu", None, None),
                ("env_override", Some("bottom-right"), Some("60")),
                ("env_invalid", Some("middle"), Some("10")),
            ] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .env_remove("LARP_PERF_OVERLAY_POS")
                    .env_remove("LARP_PERF_OVERLAY_OPACITY");
                if let Some(v) = pos_env {
                    cmd.env("LARP_PERF_OVERLAY_POS", v);
                }
                if let Some(v) = op_env {
                    cmd.env("LARP_PERF_OVERLAY_OPACITY", v);
                }
                let output = cmd.output().unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{case}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        assert!(file::default_text().contains("panel_pos = default\n"));
        assert!(file::default_text().contains("panel_opacity = default\n"));

        let path = std::env::temp_dir().join(format!("larp-panel-pos-{}.ini", std::process::id()));
        // Legacy settings.ini without panel_pos or panel_opacity must load defaults cleanly.
        let legacy = "[picture]\npanel_scale = 100%\n";
        fs::write(&path, legacy).unwrap();
        load(path.clone());

        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row_of = |target: Target| {
            SETTINGS
                .iter()
                .filter(|s| s.page == larp_game::settings::Page::Picture && !s.at_launch() && !s.ini_only())
                .position(|s| s.target == target)
                .unwrap()
        };

        match case.as_str() {
            "legacy_and_menu" => {
                assert_eq!(panel_pos(), CornerPos::TopLeft);
                assert_eq!(panel_opacity(), DEFAULT_PANEL_OPACITY);

                let pos_row = row_of(Target::PanelPos);
                let op_row = row_of(Target::PanelOpacity);
                assert_eq!(op_row, pos_row + 1);

                press(TOGGLE);
                for _ in 0..pos_row {
                    press(DOWN);
                }
                // Cycle default -> top-left -> top-right -> save!
                press(CONFIRM);
                press(RIGHT);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(panel_pos(), CornerPos::TopRight);
                let saved = fs::read_to_string(&path).unwrap();
                assert!(saved.contains("panel_pos = top-right"), "{saved}");

                // Move down to panel_opacity, cycle default -> 25% -> 40% -> save!
                press(DOWN);
                press(CONFIRM);
                press(RIGHT);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(panel_opacity(), 40);
                let saved = fs::read_to_string(&path).unwrap();
                assert!(saved.contains("panel_opacity = 40%"), "{saved}");
                press(TOGGLE);

                // Reloading saved settings.ini restores exact values.
                load(path.clone());
                assert_eq!(panel_pos(), CornerPos::TopRight);
                assert_eq!(panel_opacity(), 40);
            }
            "env_override" => {
                assert_eq!(panel_pos(), CornerPos::BottomRight);
                assert_eq!(panel_opacity(), 60);
            }
            "env_invalid" => {
                // Invalid env vars fall back to defaults safely.
                assert_eq!(panel_pos(), CornerPos::TopLeft);
                assert_eq!(panel_opacity(), DEFAULT_PANEL_OPACITY);
            }
            other => panic!("unexpected case {other}"),
        }

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn first_person_fov_has_a_native_default_and_whole_degree_choices() {
        let def = SETTINGS.iter().find(|s| s.key == "first_person_fov").unwrap();
        assert_eq!(def.target, Target::FirstPersonFov);
        assert!(!def.target.in_block());
        assert_eq!(def.when, When::Now);
        assert_eq!(parse(def, "default"), Some(None));
        assert!(file::default_text().contains("first_person_fov = default\n"));
        assert_eq!(file::values(def), "default, 70 to 120");
        for (i, value) in (70..=120).enumerate() {
            assert_eq!(parse(def, &value.to_string()), Some(Some(i)));
            assert_eq!(def.choices[i].value, f64::from(value));
        }
        assert_eq!(parse(def, "90.0"), parse(def, "90"));
        for invalid in ["", "0", "69", "121", "90.5", "NaN", "inf"] {
            assert_eq!(parse(def, invalid), None);
        }
    }

    #[test]
    fn game_default_is_a_display_label_only_for_the_upscaler() {
        for (key, expected) in [("upscaler", "Game Default (TAAU)"), ("reflex", "off")] {
            let def = SETTINGS.iter().find(|d| d.key == key).unwrap();
            let i = def.choices.iter().position(|choice| choice.text == "off").unwrap();
            let opt = Opt { def, wanted: Some(i), running: Some(i), queued: None, title: None, env: None };
            assert_eq!(opt.text(Some(i)), expected);
            assert_eq!(opt.def.choices[i].text, "off");
        }
    }

    #[test]
    fn the_output_settles_once_and_a_fallback_holds_at_later_applies() {
        let (width_at, height_at) = SETTINGS
            .iter()
            .find_map(|d| match d.target {
                Target::OutputSize {
                    width_at,
                    height_at,
                } => Some((width_at, height_at)),
                _ => None,
            })
            .unwrap();
        let mut block = vec![0u8; BLOCK_SIZE];
        let b = block.as_mut_ptr();
        let size = |b: *mut u8| unsafe {
            (
                read(b, width_at, Kind::U32) as u32,
                read(b, height_at, Kind::U32) as u32,
            )
        };
        let put = |b: *mut u8, (w, h): (u32, u32)| unsafe {
            write(b, width_at, Kind::U32, f64::from(w));
            write(b, height_at, Kind::U32, f64::from(h));
        };

        // 16:10 asked for, the patches declined: 2560x1440, and still at a
        // later apply that puts the environment's 2560x1600 back.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (2560, 1600));
        unsafe { settle_output(b, (width_at, height_at), true, &mut run, || false) };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((2560, 1440), true, (2560, 1440))
        );
        put(b, (2560, 1600));
        unsafe {
            settle_output(b, (width_at, height_at), false, &mut run, || {
                panic!("asked once")
            })
        };
        assert_eq!((run.size, size(b)), ((2560, 1440), (2560, 1440)));

        // The patches in: 16:10 stays.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (2560, 1600));
        unsafe { settle_output(b, (width_at, height_at), true, &mut run, || true) };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((2560, 1600), false, (2560, 1600))
        );

        // A listed size: the patches are not asked about.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (1920, 1080));
        unsafe {
            settle_output(b, (width_at, height_at), true, &mut run, || {
                panic!("not asked")
            })
        };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((1920, 1080), false, (1920, 1080))
        );
    }

    #[test]
    fn an_unlisted_size_without_the_patches_falls_back_to_the_listed_one_inside() {
        assert_eq!(listed_within(2560, 1600), (2560, 1440));
        assert_eq!(listed_within(3840, 2400), (3840, 2160));
        assert_eq!(listed_within(1920, 1200), (1920, 1080));
        assert_eq!(listed_within(1680, 1050), (1664, 936));
        assert_eq!(listed_within(1280, 800), (1280, 720));
        assert_eq!(listed_within(800, 600), (1280, 720));
    }

    #[test]
    fn bom_is_not_part_of_a_section_or_the_first_key() {
        use larp_game::settings::Page;
        let mut file = file::File::parse("\u{feff}hdr = on\n[picture]\nb = 1\n");
        let first = file.entries().next().unwrap();
        assert_eq!((first.line, first.key, first.value), (1, "hdr", "on"));
        file.set("hdr", "off", Page::Picture);
        assert_eq!(file.text(), "\u{feff}hdr = off\n[picture]\nb = 1\n");
        let mut file = file::File::parse("\u{feff}[picture]\r\na = 1\r\n");
        file.set("b", "2", Page::Picture);
        assert_eq!(file.text(), "\u{feff}[picture]\r\na = 1\r\nb = 2\r\n");
        assert_eq!(file::File::parse("\u{feff}; comment\n").strays().count(), 0);
        assert_eq!(file::File::parse("plain = text\n").text(), "plain = text\n");
    }

    #[test]
    fn menu_preserves_unreadable_settings_and_merges_after_recovery() {
        use std::fs;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("larp-ini-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("settings.ini");
        let def = SETTINGS.iter().find(|s| s.target == Target::FirstPersonFov).unwrap();
        let mut parsed = file::File::parse("");
        for bytes in [b"\xff\xfeh\0d\0r\0".as_slice(), b"h\0d\0r\0", b"; \xe9"] {
            fs::write(&path, bytes).unwrap();
            assert!(save_choice(&path, &mut parsed, def, "85").is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }

        let actual = "\u{feff}[picture]\r\n; keep this\r\nhdr = on\r\nfirst_person_fov = 80\r\n";
        fs::write(&path, actual).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
            assert!(save_choice(&path, &mut parsed, def, "85").is_err());
            drop(lock);
            assert_eq!(fs::read_to_string(&path).unwrap(), actual);
        }
        save_choice(&path, &mut parsed, def, "85").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), actual.replace("80", "85"));
        assert!(save(&path, Some(actual), "stale").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), actual.replace("80", "85"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
        save(&path, None, actual).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), actual);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ray_reconstruction_changes_live_and_saves_from_picture_menu() {
        let def = SETTINGS.iter().find(|setting| setting.target == Target::RayReconstruction).unwrap();
        let path = std::env::temp_dir().join(format!("larp-rr-menu-{}.ini", std::process::id()));
        let contents = "[picture]\nray_reconstruction = off\n";
        let off = parse(def, "off").unwrap();
        let on = parse(def, "on").unwrap();
        *state() = Some(State {
            path: path.clone(),
            file: file::File::parse(contents),
            opts: vec![Opt { def, wanted: off, running: off, queued: None, title: None, env: None }],
            perf_loc_wanted: None,
            perf_loc_env: None,
            menu: menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        });
        ours(def.target, Some(0.0));

        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        press(TOGGLE);
        press(CONFIRM);
        press(RIGHT);
        press(CONFIRM);
        assert!(larp_gpu::rr::asked());
        assert_eq!(state().as_ref().unwrap().opts[0].running, on);
        assert!(std::fs::read_to_string(&path).unwrap().contains("ray_reconstruction = on"));

        press(CONFIRM);
        press(LEFT);
        press(CONFIRM);
        assert!(!larp_gpu::rr::asked());
        assert_eq!(state().as_ref().unwrap().opts[0].running, off);
        assert!(std::fs::read_to_string(&path).unwrap().contains("ray_reconstruction = off"));

        press(TOGGLE);
        *state() = None;
        larp_gpu::rr::ask(None);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn display_sync_cycles_live_in_picture_and_migrates_legacy_vsync() {
        use std::fs;

        const CHILD: &str = "LARP_TEST_DISPLAY_SYNC";
        let Ok(case) = std::env::var(CHILD) else {
            let def = SETTINGS.iter().find(|s| s.target == Target::DisplaySync).unwrap();
            assert!(file::default_text().contains("display_sync = default\n"));
            let opt = Opt { def, wanted: None, running: None, queued: None, title: None, env: None };
            assert_eq!(opt.text(None), "default (no tearing)");
            assert_eq!(opt.text(parse(def, "vrr").unwrap()), "FreeSync / G-SYNC");
            assert_eq!(opt.text(parse(def, "vsync").unwrap()), "VSync");
            assert_eq!(opt.text(parse(def, "tearing").unwrap()), "Allow tearing");

            for (case, sync_env, vsync_env) in [
                ("menu_cycle", None, None),
                ("legacy_ini_vsync", None, None),
                ("env_display_sync", Some("vsync"), None),
                ("env_display_sync_default", Some("default"), None),
                ("legacy_env_vsync", None, Some("1")),
            ] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .env_remove("LARP_DISPLAY_SYNC")
                    .env_remove("LARP_VSYNC");
                if let Some(v) = sync_env {
                    cmd.env("LARP_DISPLAY_SYNC", v);
                }
                if let Some(v) = vsync_env {
                    cmd.env("LARP_VSYNC", v);
                }
                let output = cmd.output().unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{case}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        let path = std::env::temp_dir().join(format!("larp-display-sync-{}.ini", std::process::id()));
        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row = SETTINGS
            .iter()
            .filter(|s| s.page == larp_game::settings::Page::Picture && !s.at_launch() && !s.ini_only())
            .position(|s| s.target == Target::DisplaySync)
            .unwrap();

        match case.as_str() {
            "menu_cycle" => {
                let text = "[picture]\ndisplay_sync = default\nframe_rate = 40\nsync_interval = 2\n";
                fs::write(&path, text).unwrap();
                load(path.clone());
                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                for mode in ["vrr", "vsync", "tearing", "default"] {
                    press(CONFIRM);
                    press(RIGHT);
                    press(CONFIRM);
                    assert_eq!(fs::read_to_string(&path).unwrap(), text.replace("default", mode));
                    assert!(!QUEUED.load(Ordering::Acquire));
                    let status = ours_status(Target::DisplaySync);
                    // No swap chain in this test, so both immediate modes fall back.
                    assert!(
                        status.starts_with(match mode {
                            "vsync" => "VSync",
                            "default" => "No tearing",
                            _ => "Unavailable",
                        }),
                        "{mode}: {status}"
                    );
                }
                press(TOGGLE);
            }
            "legacy_ini_vsync" => {
                fs::write(&path, "[picture]\nvsync = on\n").unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("VSync"));

                fs::write(&path, "[picture]\nvsync = off\n").unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("No tearing"));

                // Explicit display_sync always wins over a leftover legacy vsync key.
                fs::write(&path, "[picture]\nvsync = on\ndisplay_sync = default\n").unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("No tearing"));

                fs::write(&path, "[picture]\ndisplay_sync = tearing\nvsync = on\n").unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("Unavailable"));
            }
            "env_display_sync" => {
                let text = "[picture]\ndisplay_sync = default\n";
                fs::write(&path, text).unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("VSync"));
                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), text);
                press(TOGGLE);
            }
            "env_display_sync_default" => {
                // `LARP_DISPLAY_SYNC=default` must override settings.ini back to no tearing.
                for saved in ["vrr", "vsync"] {
                    fs::write(&path, format!("[picture]\ndisplay_sync = {saved}\n")).unwrap();
                    load(path.clone());
                    assert!(
                        ours_status(Target::DisplaySync).starts_with("No tearing"),
                        "{saved}: {}",
                        ours_status(Target::DisplaySync)
                    );
                }
            }
            "legacy_env_vsync" => {
                fs::write(&path, "[picture]\ndisplay_sync = default\n").unwrap();
                load(path.clone());
                assert!(ours_status(Target::DisplaySync).starts_with("VSync"));
            }
            other => panic!("unexpected case {other}"),
        }

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn upscaler_scale_parses_custom_percentages_env_and_steps_in_menu() {
        use std::fs;

        const CHILD: &str = "LARP_TEST_UPSCALER_SCALE";
        let Ok(case) = std::env::var(CHILD) else {
            let def = SETTINGS.iter().find(|d| d.target == Target::UpscalerScale).unwrap();
            assert!(file::default_text().contains("upscaler_mode = default\n"));
            assert_eq!(parse(def, "default"), Some(None));
            for (preset, expected) in [
                ("native", 1.0),
                ("ultra quality", 0.77),
                ("quality", 2.0 / 3.0),
                ("balanced", 0.58),
                ("performance", 0.5),
                ("ultra performance", 1.0 / 3.0),
            ] {
                let p = parse(def, preset).unwrap();
                assert_eq!(pick_value(def, p), Some(expected), "{preset}");
                assert_eq!(pick_save_text(def, p), preset);
            }
            for (pct_text, expected) in [("33%", 0.33), ("42%", 0.42), ("77%", 0.77), ("100%", 1.0)] {
                let p = parse(def, pct_text).unwrap();
                assert_eq!(pick_value(def, p), Some(expected), "{pct_text}");
                assert_eq!(pick_save_text(def, p), pct_text);
            }
            for invalid in ["32%", "101%", "42.5%", "+42%", "-42%", "0%", "bad", ""] {
                assert_eq!(parse(def, invalid), None, "{invalid}");
            }

            for (case, env_val) in [
                ("series_x_menu", None),
                ("series_s_hides_over_77", None),
                ("env_percent", Some("42%")),
                ("env_factor", Some("0.67")),
                ("env_preset", Some("quality")),
                ("env_low_oob", Some("32%")),
                ("env_high_oob", Some("101%")),
            ] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .env_remove("LARP_UPSCALER_SCALE");
                if let Some(v) = env_val {
                    cmd.env("LARP_UPSCALER_SCALE", v);
                }
                let output = cmd.output().unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{case}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        let path = std::env::temp_dir().join(format!("larp-upscaler-scale-{}.ini", std::process::id()));
        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row = SETTINGS
            .iter()
            .filter(|s| s.page == larp_game::settings::Page::Picture && !s.at_launch() && !s.ini_only())
            .position(|s| s.target == Target::UpscalerScale)
            .unwrap();
        let current_written = || {
            let guard = state();
            let s = guard.as_ref().unwrap();
            let o = s.opts.iter().find(|o| o.def.target == Target::UpscalerScale).unwrap();
            (o.text(o.wanted), o.written())
        };

        match case.as_str() {
            "series_x_menu" => {
                larp_gpu::console::set(larp_gpu::console::Console::SeriesX);
                let text = "[picture]\nupscaler_mode = 42%\n";
                fs::write(&path, text).unwrap();
                load(path.clone());
                assert_eq!(current_written(), ("42%".to_owned(), Some(0.42)));

                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = 43%\n");
                assert_eq!(current_written(), ("43%".to_owned(), Some(0.42)));

                press(CONFIRM);
                press(LEFT);
                press(LEFT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = 41%\n");
                press(TOGGLE);

                // Reloading saved custom percentage restores it cleanly.
                load(path.clone());
                assert_eq!(current_written(), ("41%".to_owned(), Some(0.41)));

                // Wrapping across 100% <-> default works on Series X.
                fs::write(&path, "[picture]\nupscaler_mode = 100%\n").unwrap();
                load(path.clone());
                assert_eq!(current_written(), ("100%".to_owned(), Some(1.0)));
                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = default\n");
                press(CONFIRM);
                press(LEFT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = 100%\n");
                press(TOGGLE);
            }
            "series_s_hides_over_77" => {
                larp_gpu::console::set(larp_gpu::console::Console::SeriesS);
                fs::write(&path, "[picture]\nupscaler_mode = 77%\n").unwrap();
                load(path.clone());
                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                // Stepping right from 77% skips hidden 78%..=100% straight to default.
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = default\n");
                // Stepping right from default skips hidden native straight to ultra quality.
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = ultra quality\n");
                // Stepping left twice goes default -> 77% (skipping hidden 100%..=78%).
                press(CONFIRM);
                press(LEFT);
                press(LEFT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), "[picture]\nupscaler_mode = 77%\n");
                press(TOGGLE);
            }
            "env_percent" => {
                fs::write(&path, "[picture]\nupscaler_mode = quality\n").unwrap();
                load(path.clone());
                assert_eq!(current_written().1, Some(0.42));
            }
            "env_factor" => {
                fs::write(&path, "[picture]\nupscaler_mode = quality\n").unwrap();
                load(path.clone());
                assert_eq!(current_written().1, Some(0.67));
            }
            "env_preset" => {
                fs::write(&path, "[picture]\nupscaler_mode = 42%\n").unwrap();
                load(path.clone());
                assert_eq!(current_written().1, Some(2.0 / 3.0));
            }
            "env_low_oob" | "env_high_oob" => {
                // Invalid out-of-range env values are ignored and fall back to the file.
                fs::write(&path, "[picture]\nupscaler_mode = 42%\n").unwrap();
                load(path.clone());
                assert_eq!(current_written(), ("42%".to_owned(), Some(0.42)));
            }
            other => panic!("unexpected case {other}"),
        }

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn lens_flares_toggles_live_saves_and_respects_environment() {
        use std::fs;

        const CHILD: &str = "LARP_TEST_LENS_FLARES";
        let Ok(case) = std::env::var(CHILD) else {
            let def = SETTINGS.iter().find(|d| d.target == Target::LensFlares).unwrap();
            assert_eq!(def.when, When::Now);
            assert_eq!(def.env, Some("LARP_LENS_FLARES"));
            assert!(file::default_text().contains("lens_flares = default\n"));

            for (case, env_val) in [
                ("menu_live", None),
                ("env_off", Some("off")),
                ("env_zero", Some("0")),
                ("env_on", Some("1")),
            ] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                    .env(CHILD, case)
                    .env_remove("LARP_LENS_FLARES");
                if let Some(v) = env_val {
                    cmd.env("LARP_LENS_FLARES", v);
                }
                let output = cmd.output().unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    output.status.success() && stdout.contains("1 passed;"),
                    "{case}: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };

        let path = std::env::temp_dir().join(format!("larp-lens-flares-{}.ini", std::process::id()));
        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        let row = SETTINGS
            .iter()
            .filter(|s| s.page == larp_game::settings::Page::Picture && !s.at_launch() && !s.ini_only())
            .position(|s| s.target == Target::LensFlares)
            .unwrap();

        match case.as_str() {
            "menu_live" => {
                let text = "[picture]\nlens_flares = default\n";
                fs::write(&path, text).unwrap();
                load(path.clone());
                assert!(crate::screenfx::lens_flares_enabled());

                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                for (expected_text, enabled) in [("off", false), ("on", true), ("default", true)] {
                    press(CONFIRM);
                    press(RIGHT);
                    press(CONFIRM);
                    assert_eq!(crate::screenfx::lens_flares_enabled(), enabled);
                    assert_eq!(
                        fs::read_to_string(&path).unwrap(),
                        text.replace("default", expected_text)
                    );
                    assert!(!QUEUED.load(Ordering::Acquire));
                }
                press(TOGGLE);

                // Reloading saved off state disables lens flares at startup.
                fs::write(&path, "[picture]\nlens_flares = off\n").unwrap();
                load(path.clone());
                assert!(!crate::screenfx::lens_flares_enabled());
            }
            "env_off" | "env_zero" => {
                let text = "[picture]\nlens_flares = on\n";
                fs::write(&path, text).unwrap();
                load(path.clone());
                assert!(!crate::screenfx::lens_flares_enabled());
                press(TOGGLE);
                for _ in 0..row {
                    press(DOWN);
                }
                press(CONFIRM);
                press(RIGHT);
                press(CONFIRM);
                assert_eq!(fs::read_to_string(&path).unwrap(), text);
                press(TOGGLE);
            }
            "env_on" => {
                fs::write(&path, "[picture]\nlens_flares = off\n").unwrap();
                load(path.clone());
                assert!(crate::screenfx::lens_flares_enabled());
            }
            other => panic!("unexpected case {other}"),
        }

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn hdr_picture_settings_display_and_save_cleanly() {
        assert_eq!(black_level_at(), Some(0x488));
        let defaults = file::default_text();
        for (key, sample, display) in [
            ("hdr_peak_brightness", "1000", "1000 nits"),
            ("hdr_black_level", "50", "50"),
            ("hdr_brightness", "50", "50"),
            ("hdr_paper_white", "203", "203 nits"),
        ] {
            let def = SETTINGS.iter().find(|s| s.key == key).expect(key);
            assert!(defaults.contains(&format!("{key} = default\n")), "{key}");
            let pick = parse(def, sample).expect(key);
            assert_eq!(pick_save_text(def, pick), sample, "{key}");
            let opt = Opt { def, wanted: pick, running: pick, queued: None, title: None, env: None };
            assert_eq!(opt.text(pick), display, "{key}");
        }
    }

    #[test]
    fn hdr_step_cycles_safely_and_guards_stale_apply_and_live_edits() {
        let ready = HdrStepInput {
            world_drawn: true,
            hdr_active: true,
            busy: false,
            any_queued: false,
            black_level_queued: false,
        };

        // 1. Normal cycle for 50 -> 51 -> 50 and upper-bound 100 -> 99 -> 100.
        for (start, mid) in [(50, 51), (0, 1), (100, 99)] {
            let step = HdrStep::new();
            assert_eq!(step.plan(HdrStepInput { world_drawn: false, ..ready }, || start), None);
            assert!(!step.is_done());
            assert_eq!(step.plan(HdrStepInput { busy: true, ..ready }, || start), None);
            assert_eq!(step.plan(HdrStepInput { any_queued: true, ..ready }, || start), None);
            assert_eq!(step.plan(ready, || start), Some((start, mid, true)));
            assert!(step.is_given());
            // While busy, a repeated poll keeps waiting for the apply.
            assert_eq!(step.plan(HdrStepInput { busy: true, ..ready }, || start), None);
            assert!(step.is_given());
            // Apply sees STEP_GIVEN, returns stepped value, advances to STEP_BACK.
            assert_eq!(step.on_apply(), Some(mid));
            assert!(!step.is_given());
            assert_eq!(step.on_apply(), None);
            // Next frame restores `start` and finishes.
            assert_eq!(step.plan(ready, || mid), Some((mid, start, false)));
            assert!(step.is_done());
            assert_eq!(step.plan(ready, || start), None);
        }

        // 2. SDR run completes immediately without touching the manager.
        let sdr = HdrStep::new();
        assert_eq!(sdr.plan(HdrStepInput { hdr_active: false, ..ready }, || 50), None);
        assert!(sdr.is_done());

        // 3. STEP_GIVEN with !busy (apply never fired) cancels cleanly instead of sticking forever.
        let stuck = HdrStep::new();
        assert_eq!(stuck.plan(ready, || 50), Some((50, 51, true)));
        assert!(stuck.is_given());
        assert_eq!(stuck.plan(ready, || 50), None);
        assert!(stuck.is_done());
        assert_eq!(stuck.on_apply(), None);

        // 4. Live edit in the title's own menu before STEP_BACK is preserved.
        let title_edit = HdrStep::new();
        assert_eq!(title_edit.plan(ready, || 50), Some((50, 51, true)));
        assert_eq!(title_edit.on_apply(), Some(51));
        assert_eq!(title_edit.plan(ready, || 35), None);
        assert!(title_edit.is_done());

        // 5. Live F10 edit to hdr_black_level before STEP_BACK yields to QUEUED.
        let f10_edit = HdrStep::new();
        assert_eq!(f10_edit.plan(ready, || 50), Some((50, 51, true)));
        assert_eq!(f10_edit.on_apply(), Some(51));
        assert_eq!(
            f10_edit.plan(HdrStepInput { any_queued: true, black_level_queued: true, ..ready }, || 51),
            None
        );
        assert!(f10_edit.is_done());
    }
}
