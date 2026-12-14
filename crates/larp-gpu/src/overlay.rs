//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`larp_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads. The performance panel is rasterized and
//! uploaded by its own worker, so a present only records the copy.

mod font;
pub mod perf;
mod temps;

pub use temps::shutdown as shutdown_temps;

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A menu row with an inline track between two grid columns. The mark
    /// is in 65,535ths of the track.
    Slider { selected: bool, start: u16, end: u16, mark: u16 },
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]), the middle of its top ([`show_at_top`]) and the
/// middle of its bottom ([`show_toast`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    Toast = 3,
    Coop = 4,
}

const PLACES: [Place; 5] = [Place::Middle, Place::Corner, Place::Top, Place::Toast, Place::Coop];
/// Z-order for drawing active panels: F9 corner first (already RENDER_TARGET
/// after UI plane blending when translucent), then banners/co-op HUD/toasts,
/// and F10 settings menu (`Place::Middle`) last so the interactive menu is
/// never obscured by F9 at small outputs or large F9 scales.
const DRAW_ORDER: [Place; 5] = [Place::Corner, Place::Top, Place::Coop, Place::Toast, Place::Middle];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Panel)>>,
}

static SLOTS: [Slot; 5] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; 5];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    mark_shown(place);
}

fn mark_shown(place: Place) {
    let slot = &SLOTS[place as usize];
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Minimum, maximum, and default background/border opacity for the F9 performance overlay.
pub const MIN_PANEL_OPACITY: u32 = 25;
pub const MAX_PANEL_OPACITY: u32 = 100;
pub const DEFAULT_PANEL_OPACITY: u32 = 85;

/// Screen corner where the F9 performance overlay is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CornerPos {
    #[default]
    TopLeft = 0,
    TopRight = 1,
    BottomLeft = 2,
    BottomRight = 3,
}

impl CornerPos {
    /// All four supported corners in menu order.
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// Parses a `LARP_PERF_OVERLAY_POS` / `settings.ini` position string (case-insensitive, trimmed).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "top-left" | "top_left" | "topleft" | "tl" => Some(Self::TopLeft),
            "top-right" | "top_right" | "topright" | "tr" => Some(Self::TopRight),
            "bottom-left" | "bottom_left" | "bottomleft" | "bl" => Some(Self::BottomLeft),
            "bottom-right" | "bottom_right" | "bottomright" | "br" => Some(Self::BottomRight),
            _ => None,
        }
    }

    pub const fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::TopRight,
            2 => Self::BottomLeft,
            3 => Self::BottomRight,
            _ => Self::TopLeft,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }
}

/// Parses a `LARP_PERF_OVERLAY_OPACITY` value: integer percent `25..=100`
/// (with optional trailing `%`).
pub fn parse_panel_opacity(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let digits = trimmed.strip_suffix('%').unwrap_or(trimmed).trim();
    let v = digits.parse::<u32>().ok()?;
    (MIN_PANEL_OPACITY..=MAX_PANEL_OPACITY).contains(&v).then_some(v)
}

/// Converts a panel opacity percentage (`25..=100`) to an 8-bit alpha byte.
pub(crate) fn opacity_to_alpha(percent: u32) -> u8 {
    let clamped = percent.clamp(MIN_PANEL_OPACITY, MAX_PANEL_OPACITY);
    ((clamped * 255 + 50) / 100) as u8
}

/// Whether the F9 performance overlay shows an optional live location row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocationMode {
    #[default]
    Off = 0,
    District = 1,
    Coords = 2,
}

impl LocationMode {
    /// All supported modes in menu order.
    pub const ALL: [Self; 3] = [Self::Off, Self::District, Self::Coords];

    /// Parses a `LARP_PERF_OVERLAY_LOC` / `settings.ini` mode string (case-insensitive, trimmed).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "0" | "none" | "false" => Some(Self::Off),
            "district" | "zone" | "name" | "1" => Some(Self::District),
            "coords" | "coord" | "xyz" | "xy" | "2" => Some(Self::Coords),
            _ => None,
        }
    }

    pub const fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::District,
            2 => Self::Coords,
            _ => Self::Off,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::District => "district",
            Self::Coords => "coords",
        }
    }
}

/// Maximum ASCII characters for the F9 `Loc` value column (`COLUMNS = 30`, `"Loc"` = 3, gap >= 2).
const MAX_LOC_VALUE_LEN: usize = 25;

fn sanitize_ascii_location(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '\'' | '.' | '/' | '&' | ',' => Some(ch),
            'ä' | 'á' | 'à' | 'â' | 'ã' => Some('a'),
            'Ä' | 'Á' | 'À' | 'Â' | 'Ã' => Some('A'),
            'é' | 'è' | 'ê' | 'ë' => Some('e'),
            'É' | 'È' | 'Ê' | 'Ë' => Some('E'),
            'í' | 'ì' | 'î' | 'ï' => Some('i'),
            'Í' | 'Ì' | 'Î' | 'Ï' => Some('I'),
            'ö' | 'ó' | 'ò' | 'ô' | 'õ' => Some('o'),
            'Ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' => Some('O'),
            'ü' | 'ú' | 'ù' | 'û' => Some('u'),
            'Ü' | 'Ú' | 'Ù' | 'Û' => Some('U'),
            'ñ' => Some('n'),
            'Ñ' => Some('N'),
            'ß' => Some('s'),
            c if c.is_whitespace() => Some(' '),
            _ => None,
        };
        if let Some(c) = mapped {
            if c == ' ' {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(c);
                prev_space = false;
            }
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_ascii(text: &str, max_len: usize) -> String {
    if text.len() <= max_len {
        return text.to_owned();
    }
    if max_len <= 1 {
        return text.chars().take(max_len).collect();
    }
    let trimmed = text[..max_len].trim_end();
    if trimmed.len() == max_len {
        let mut s = text[..max_len - 1].trim_end().to_owned();
        s.push('.');
        s
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn format_location_value(
    mode: LocationMode,
    district: &str,
    coords: Option<[i32; 2]>,
) -> Option<String> {
    let clean = sanitize_ascii_location(district);
    match mode {
        LocationMode::Off => None,
        LocationMode::District => (!clean.is_empty()).then(|| truncate_ascii(&clean, MAX_LOC_VALUE_LEN)),
        LocationMode::Coords => match (clean.is_empty(), coords) {
            (true, None) => None,
            (false, None) => Some(truncate_ascii(&clean, MAX_LOC_VALUE_LEN)),
            (true, Some([x, y])) => Some(truncate_ascii(&format!("{x},{y}"), MAX_LOC_VALUE_LEN)),
            (false, Some([x, y])) => {
                let xy = format!("{x},{y}");
                if clean.len() + 1 + xy.len() <= MAX_LOC_VALUE_LEN {
                    Some(format!("{clean} {xy}"))
                } else if xy.len() + 4 <= MAX_LOC_VALUE_LEN {
                    let avail = MAX_LOC_VALUE_LEN - xy.len() - 1;
                    let short = truncate_ascii(&clean, avail);
                    Some(format!("{short} {xy}"))
                } else {
                    Some(truncate_ascii(&xy, MAX_LOC_VALUE_LEN))
                }
            }
        },
    }
}

#[derive(Default)]
struct LiveLocation {
    district_raw: String,
    coords_xy: Option<[i32; 2]>,
    district_text: Option<String>,
    coords_text: Option<String>,
}

static LIVE_LOCATION: Mutex<LiveLocation> = Mutex::new(LiveLocation {
    district_raw: String::new(),
    coords_xy: None,
    district_text: None,
    coords_text: None,
});
static LIVE_LOCATION_GEN: AtomicU64 = AtomicU64::new(0);

/// Updates the live player district and world coordinates displayed by the
/// optional F9 `Loc` row. Lock-brief and allocation-free when unchanged.
pub fn set_live_location(district: &str, coords: Option<[f32; 3]>) {
    let rounded = coords.and_then(|[x, y, z]| {
        (x.is_finite() && y.is_finite() && z.is_finite())
            .then_some([x.round() as i32, y.round() as i32])
    });
    let trimmed = district.trim();
    let mut loc = LIVE_LOCATION.lock().unwrap_or_else(|e| e.into_inner());
    if loc.district_raw == trimmed && loc.coords_xy == rounded {
        return;
    }
    loc.district_raw.clear();
    loc.district_raw.push_str(trimmed);
    loc.coords_xy = rounded;
    loc.district_text = format_location_value(LocationMode::District, trimmed, rounded);
    loc.coords_text = format_location_value(LocationMode::Coords, trimmed, rounded);
    LIVE_LOCATION_GEN.fetch_add(1, Ordering::Release);
}

pub(crate) fn live_location_gen() -> u64 {
    LIVE_LOCATION_GEN.load(Ordering::Acquire)
}

pub(crate) fn live_location_text(mode: LocationMode) -> Option<String> {
    if mode == LocationMode::Off {
        return None;
    }
    let loc = LIVE_LOCATION.lock().unwrap_or_else(|e| e.into_inner());
    match mode {
        LocationMode::Off => None,
        LocationMode::District => loc.district_text.clone(),
        LocationMode::Coords => loc.coords_text.clone(),
    }
}

/// Sentinel meaning the corresponding env var has not been lazily loaded yet.
const UNSET_U32: u32 = u32::MAX;

/// F9 size relative to the monitor's text scale. At 96 DPI, 50% of the
/// normal 0.75 scale would be below the renderer's 0.5 glyph scale floor.
static PANEL_PERCENT: AtomicU32 = AtomicU32::new(100);
/// F9 screen corner (`CornerPos as u32`, or `UNSET_U32` before first env read).
static PANEL_POS: AtomicU32 = AtomicU32::new(UNSET_U32);
/// F9 panel background/border opacity in percent `25..=100` (`UNSET_U32` before first env read).
static PANEL_OPACITY: AtomicU32 = AtomicU32::new(UNSET_U32);
/// F9 optional live location row mode (`LocationMode as u32`, or `UNSET_U32` before first env read).
static PANEL_LOC: AtomicU32 = AtomicU32::new(UNSET_U32);

/// Clean HUD toggle: hides the title's UI/HUD plane during active gameplay
/// for clean screenshots and clips while keeping Pause/Map menus and Absinth's
/// F10 overlay usable.
static CLEAN_HUD: AtomicBool = AtomicBool::new(false);
/// True while active gameplay is on screen (or when no presence hook tracks
/// pause/frontend state); false on Pause Menu, Map, Main Menu, or Loading.
static CLEAN_HUD_GAMEPLAY_ACTIVE: AtomicBool = AtomicBool::new(true);

/// Enables or disables Clean HUD mode.
pub fn set_clean_hud(enabled: bool) {
    CLEAN_HUD.store(enabled, Ordering::Release);
}

/// Returns whether Clean HUD mode is enabled.
pub fn clean_hud() -> bool {
    CLEAN_HUD.load(Ordering::Acquire)
}

/// Toggles Clean HUD mode and returns the new state (`true` = HUD hidden).
pub fn toggle_clean_hud() -> bool {
    !CLEAN_HUD.fetch_xor(true, Ordering::AcqRel)
}

/// Reports whether the title is currently in unpaused active gameplay so Clean
/// HUD automatically reveals the title's UI plane on Pause/Map/Main Menu.
pub fn set_clean_hud_gameplay_active(active: bool) {
    CLEAN_HUD_GAMEPLAY_ACTIVE.store(active, Ordering::Release);
}

/// True when `Host::present` should omit the title's UI/HUD overlay plane(s).
pub(crate) fn clean_hud_suppressing() -> bool {
    CLEAN_HUD.load(Ordering::Acquire) && CLEAN_HUD_GAMEPLAY_ACTIVE.load(Ordering::Acquire)
}

/// Sets the F9 performance overlay location row mode for the next refresh.
pub fn ask_panel_loc(mode: LocationMode) {
    PANEL_LOC.store(mode as u32, Ordering::Relaxed);
}

/// The active F9 performance overlay location row mode (defaults to `Off`,
/// reading `LARP_PERF_OVERLAY_LOC` if not explicitly configured).
pub fn panel_loc() -> LocationMode {
    let cur = PANEL_LOC.load(Ordering::Relaxed);
    if cur != UNSET_U32 {
        return LocationMode::from_u32(cur);
    }
    let parsed = std::env::var("LARP_PERF_OVERLAY_LOC")
        .ok()
        .and_then(|v| LocationMode::parse(&v))
        .unwrap_or(LocationMode::Off);
    let _ = PANEL_LOC.compare_exchange(UNSET_U32, parsed as u32, Ordering::AcqRel, Ordering::Relaxed);
    LocationMode::from_u32(PANEL_LOC.load(Ordering::Relaxed))
}

/// Resize the F9 panel on its next drawing, within 75% to 200%.
pub fn ask_panel_scale(percent: u32) {
    PANEL_PERCENT.store(percent.clamp(75, 200), Ordering::Relaxed);
}

/// The requested F9 size before fitting the panel to the output.
pub fn panel_scale() -> u32 {
    PANEL_PERCENT.load(Ordering::Relaxed)
}

/// Sets the F9 performance overlay corner for the next present.
pub fn ask_panel_pos(pos: CornerPos) {
    PANEL_POS.store(pos as u32, Ordering::Relaxed);
}

/// The active F9 performance overlay corner (defaults to `TopLeft`, reading
/// `LARP_PERF_OVERLAY_POS` if not explicitly configured).
pub fn panel_pos() -> CornerPos {
    let cur = PANEL_POS.load(Ordering::Relaxed);
    if cur != UNSET_U32 {
        return CornerPos::from_u32(cur);
    }
    let parsed = std::env::var("LARP_PERF_OVERLAY_POS")
        .ok()
        .and_then(|v| CornerPos::parse(&v))
        .unwrap_or(CornerPos::TopLeft);
    let _ = PANEL_POS.compare_exchange(UNSET_U32, parsed as u32, Ordering::AcqRel, Ordering::Relaxed);
    CornerPos::from_u32(PANEL_POS.load(Ordering::Relaxed))
}

/// Sets the F9 performance overlay background/border opacity (`25..=100`).
pub fn ask_panel_opacity(percent: u32) {
    PANEL_OPACITY.store(
        percent.clamp(MIN_PANEL_OPACITY, MAX_PANEL_OPACITY),
        Ordering::Relaxed,
    );
}

/// The active F9 performance overlay background/border opacity (`25..=100`,
/// defaults to `85`, reading `LARP_PERF_OVERLAY_OPACITY` if not explicitly configured).
pub fn panel_opacity() -> u32 {
    let cur = PANEL_OPACITY.load(Ordering::Relaxed);
    if cur != UNSET_U32 {
        return cur;
    }
    let parsed = std::env::var("LARP_PERF_OVERLAY_OPACITY")
        .ok()
        .and_then(|v| parse_panel_opacity(&v))
        .unwrap_or(DEFAULT_PANEL_OPACITY);
    let _ = PANEL_OPACITY.compare_exchange(UNSET_U32, parsed, Ordering::AcqRel, Ordering::Relaxed);
    PANEL_OPACITY.load(Ordering::Relaxed)
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// Optional auto-hide deadline for ephemeral bottom toasts (e.g. Clean HUD
/// toggle confirmation). Fast-gated by `HAS_TOAST_EXPIRY` so normal presents
/// never touch the mutex.
static HAS_TOAST_EXPIRY: AtomicBool = AtomicBool::new(false);
static TOAST_EXPIRES_AT: Mutex<Option<Instant>> = Mutex::new(None);

fn clear_toast_expiry() {
    if HAS_TOAST_EXPIRY.swap(false, Ordering::AcqRel) {
        *TOAST_EXPIRES_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

pub(crate) fn expire_timed_toast_at(now: Instant) {
    if !HAS_TOAST_EXPIRY.load(Ordering::Acquire) {
        return;
    }
    let expired = {
        let mut guard = TOAST_EXPIRES_AT.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            Some(deadline) if now >= deadline => {
                *guard = None;
                HAS_TOAST_EXPIRY.store(false, Ordering::Release);
                true
            }
            None => {
                HAS_TOAST_EXPIRY.store(false, Ordering::Release);
                false
            }
            Some(_) => false,
        }
    };
    if expired {
        take_away(Place::Toast);
    }
}

/// Shows `panel` centered near the bottom edge from the next present on, in
/// place of any previous toast there.
pub fn show_toast(panel: Panel) {
    clear_toast_expiry();
    put(Place::Toast, panel);
}

/// Shows an ephemeral bottom toast that hides automatically after `duration`
/// without any background thread or persistent overlay artifacts.
pub fn show_timed_toast(panel: Panel, duration: Duration) {
    let deadline = Instant::now() + duration;
    *TOAST_EXPIRES_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(deadline);
    HAS_TOAST_EXPIRY.store(true, Ordering::Release);
    put(Place::Toast, panel);
}

/// Shows a crisp 1.5-second Clean HUD status toast that vanishes cleanly so
/// subsequent screenshots have zero overlay.
pub fn show_clean_hud_toast(hidden: bool, hotkey: &str) {
    let text = if hidden {
        format!("HUD hidden ({hotkey})")
    } else {
        "HUD restored".to_owned()
    };
    let tone = if hidden { Tone::Value } else { Tone::Now };
    let columns = (text.chars().count() as u16).saturating_add(4).max(18);
    let panel = Panel {
        columns,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span { column: 2, text, tone }],
        }],
    };
    show_timed_toast(panel, Duration::from_millis(1500));
}

/// Shows a crisp 1.5-second bottom toast after a lossless `F12` screenshot is
/// saved to the Photos directory.
pub fn show_screenshot_toast() {
    let text = "Screenshot saved".to_owned();
    let columns = (text.chars().count() as u16).saturating_add(4).max(20);
    let panel = Panel {
        columns,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 2,
                text,
                tone: Tone::Now,
            }],
        }],
    };
    show_timed_toast(panel, Duration::from_millis(1500));
}

/// Hides the bottom toast panel from the next present on.
pub fn hide_toast() {
    clear_toast_expiry();
    take_away(Place::Toast);
}

/// Shows the Co-op HUD panel in the top-right corner (or top-left if F9
/// occupies top-right) from the next present on.
pub fn show_coop(panel: Panel) {
    put(Place::Coop, panel);
}

/// Hides the Co-op HUD panel from the next present on.
pub fn hide_coop() {
    take_away(Place::Coop);
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    expire_timed_toast_at(Instant::now());
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look { scale: scale as f32, margin: MARGIN, row: ROW_H, border: true }
    }

    /// The corner and top banner panels: closer set, with a crisp launcher card border.
    fn corner(scale: f32) -> Look {
        Look { scale, margin: 12, row: 22, border: true }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

/// Theme palette for all in-game overlays (F9 performance HUD, F10 settings
/// menu, and pipeline compilation banner). Mirrors the VODKA launcher's CSS
/// design tokens (`launcher/src/theme.css`), defaulting to **Ember** (dark
/// volcanic charcoal & orange) and overridable via `LARP_OVERLAY_THEME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverlayPalette {
    bg: [u8; 3],
    bg_elevated: [u8; 3],
    surface: [u8; 3],
    surface_hover: [u8; 3],
    border: [u8; 3],
    border_strong: [u8; 3],
    fg: [u8; 3],
    fg_muted: [u8; 3],
    fg_subtle: [u8; 3],
    accent: [u8; 3],
    ok: [u8; 3],
    warn: [u8; 3],
    danger: [u8; 3],
}

fn blend(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round().clamp(0.0, 255.0) as u8)
}

fn parse_hex_rgb(value: &str) -> Option<[u8; 3]> {
    let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

impl OverlayPalette {
    const EMBER: Self = Self {
        bg: [0x0c, 0x0b, 0x0a],
        bg_elevated: [0x14, 0x12, 0x10],
        surface: [0x1c, 0x19, 0x17],
        surface_hover: [0x26, 0x22, 0x1f],
        border: [0x2a, 0x25, 0x22],
        border_strong: [0x43, 0x3b, 0x35],
        fg: [0xf5, 0xf2, 0xee],
        fg_muted: [0xa8, 0x9f, 0x96],
        fg_subtle: [0x73, 0x6a, 0x62],
        accent: [0xf9, 0x73, 0x16],
        ok: [0x4a, 0xde, 0x80],
        warn: [0xfb, 0xbf, 0x24],
        danger: [0xf8, 0x71, 0x71],
    };

    const OBSIDIAN: Self = Self {
        bg: [0x0c, 0x0c, 0x0c],
        bg_elevated: [0x12, 0x12, 0x12],
        surface: [0x18, 0x18, 0x18],
        surface_hover: [0x22, 0x22, 0x22],
        border: [0x26, 0x26, 0x26],
        border_strong: [0x3e, 0x3e, 0x3e],
        fg: [0xf2, 0xf2, 0xf2],
        fg_muted: [0xa3, 0xa3, 0xa3],
        fg_subtle: [0x6e, 0x6e, 0x6e],
        accent: [0xf5, 0xf5, 0xf5],
        ok: [0x7f, 0xa6, 0x8a],
        warn: [0xbf, 0xa0, 0x6c],
        danger: [0xbf, 0x75, 0x75],
    };

    const PAPER: Self = Self {
        bg: [0xf7, 0xf6, 0xf3],
        bg_elevated: [0xfd, 0xfd, 0xfc],
        surface: [0xef, 0xed, 0xe8],
        surface_hover: [0xe5, 0xe2, 0xdb],
        border: [0xde, 0xdb, 0xd4],
        border_strong: [0xb5, 0xb0, 0xa6],
        fg: [0x14, 0x14, 0x13],
        fg_muted: [0x52, 0x50, 0x4c],
        fg_subtle: [0x82, 0x7f, 0x78],
        accent: [0x14, 0x14, 0x13],
        ok: [0x3f, 0x6b, 0x4b],
        warn: [0x8f, 0x6c, 0x2e],
        danger: [0x94, 0x3d, 0x3d],
    };

    const ZINC: Self = Self {
        bg: [0x18, 0x18, 0x1b],
        bg_elevated: [0x1f, 0x1f, 0x23],
        surface: [0x27, 0x27, 0x2c],
        surface_hover: [0x31, 0x31, 0x38],
        border: [0x32, 0x32, 0x3a],
        border_strong: [0x4d, 0x4d, 0x59],
        fg: [0xf4, 0xf4, 0xf6],
        fg_muted: [0xa1, 0xa1, 0xaa],
        fg_subtle: [0x71, 0x71, 0x7a],
        accent: [0xf4, 0xf4, 0xf6],
        ok: [0x7e, 0xa6, 0x8d],
        warn: [0xc2, 0xa4, 0x6e],
        danger: [0xc2, 0x78, 0x7c],
    };

    const CHALK: Self = Self {
        bg: [0xe6, 0xe6, 0xe4],
        bg_elevated: [0xf0, 0xf0, 0xee],
        surface: [0xdc, 0xdc, 0xd9],
        surface_hover: [0xd0, 0xd0, 0xcc],
        border: [0xc4, 0xc4, 0xc0],
        border_strong: [0x92, 0x92, 0x8d],
        fg: [0x17, 0x17, 0x17],
        fg_muted: [0x4a, 0x4a, 0x48],
        fg_subtle: [0x72, 0x72, 0x6f],
        accent: [0x1a, 0x1a, 0x1a],
        ok: [0x38, 0x61, 0x44],
        warn: [0x87, 0x64, 0x28],
        danger: [0x8c, 0x38, 0x38],
    };

    const INK: Self = Self {
        bg: [0x00, 0x00, 0x00],
        bg_elevated: [0x08, 0x08, 0x08],
        surface: [0x11, 0x11, 0x11],
        surface_hover: [0x1d, 0x1d, 0x1d],
        border: [0x2c, 0x2c, 0x2c],
        border_strong: [0x68, 0x68, 0x68],
        fg: [0xff, 0xff, 0xff],
        fg_muted: [0xc2, 0xc2, 0xc2],
        fg_subtle: [0x80, 0x80, 0x80],
        accent: [0xff, 0xff, 0xff],
        ok: [0xff, 0xff, 0xff],
        warn: [0xb8, 0xb8, 0xb8],
        danger: [0xff, 0xff, 0xff],
    };

    fn from_preset(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "ember" => Some(Self::EMBER),
            "obsidian" => Some(Self::OBSIDIAN),
            "paper" => Some(Self::PAPER),
            "zinc" => Some(Self::ZINC),
            "chalk" => Some(Self::CHALK),
            "ink" => Some(Self::INK),
            _ => None,
        }
    }

    fn parse(spec: &str) -> Self {
        let mut p = Self::EMBER;
        for part in spec.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((key, val)) = part.split_once('=') {
                if key.eq_ignore_ascii_case("preset") {
                    if let Some(preset) = Self::from_preset(val) {
                        p = preset;
                    }
                    continue;
                }
                let Some(rgb) = parse_hex_rgb(val) else { continue };
                match key.trim().to_ascii_lowercase().as_str() {
                    "bg" => p.bg = rgb,
                    "bg-elevated" => p.bg_elevated = rgb,
                    "surface" => p.surface = rgb,
                    "surface-hover" => p.surface_hover = rgb,
                    "border" => p.border = rgb,
                    "border-strong" => p.border_strong = rgb,
                    "fg" => p.fg = rgb,
                    "fg-muted" => p.fg_muted = rgb,
                    "fg-subtle" => p.fg_subtle = rgb,
                    "accent" => p.accent = rgb,
                    "ok" => p.ok = rgb,
                    "warn" => p.warn = rgb,
                    "danger" => p.danger = rgb,
                    _ => {}
                }
            } else if let Some(preset) = Self::from_preset(part) {
                p = preset;
            }
        }
        p
    }

    fn selected_band(&self) -> [u8; 3] {
        blend(self.surface, self.accent, 0.20)
    }

    fn text(&self) -> [u8; 3] {
        blend(self.fg, self.fg_muted, 0.12)
    }
}

fn palette() -> &'static OverlayPalette {
    static PALETTE: OnceLock<OverlayPalette> = OnceLock::new();
    PALETTE.get_or_init(|| {
        std::env::var("LARP_OVERLAY_THEME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| OverlayPalette::parse(&s))
            .unwrap_or(OverlayPalette::EMBER)
    })
}

pub(crate) fn accent_rgb() -> [u8; 3] {
    palette().accent
}

pub(crate) fn ok_rgb() -> [u8; 3] {
    palette().ok
}

pub(crate) fn free_rgb() -> [u8; 3] {
    palette().border_strong
}

pub(crate) fn other_rgb() -> [u8; 3] {
    palette().fg_subtle
}

pub(crate) fn unnamed_rgb() -> [u8; 3] {
    palette().surface_hover
}

fn tone(t: Tone) -> [u8; 3] {
    let p = palette();
    match t {
        Tone::Heading => p.fg,
        Tone::Text => p.text(),
        Tone::Dim => p.fg_muted,
        Tone::Value => p.accent,
        Tone::Fixed => p.warn,
        Tone::Now => p.ok,
        Tone::Later => p.warn,
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected | Band::Slider { .. } => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// The pointer's fractional column on the settings slider row. During a
/// drag keep tracking horizontally even if the pointer leaves the row.
/// The cursor is normalized to the client area, which may stretch the output.
pub fn menu_slider_column(output: (u32, u32), cursor: [f32; 2], dragging: bool) -> Option<f32> {
    let slot = &SLOTS[Place::Middle as usize];
    if !slot.shown.load(Ordering::Acquire) {
        return None;
    }
    let guard = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
    slider_column(&guard.as_ref()?.1, output, cursor, dragging)
}

fn slider_column(panel: &Panel, (width, height): (u32, u32), [x, y]: [f32; 2], dragging: bool) -> Option<f32> {
    let s = scale(panel, width, height);
    if s == 0 {
        return None;
    }
    let look = Look::menu(s);
    let (w, h) = size(panel, &look);
    let local = |v: f32, output, extent| (v * output as f32 - ((output - extent * s) / 2) as f32) / s as f32;
    let y = local(y, height, h);
    let mut at = top(panel, &look);
    for row in &panel.rows {
        let bottom = at + row_height(&row.band, &look);
        if matches!(row.band, Band::Slider { .. }) && (dragging || (at as f32..bottom as f32).contains(&y)) {
            return Some((local(x, width, w) - look.margin as f32) / CELL_W as f32);
        }
        at = bottom;
    }
    None
}

/// A panel drawn: `width` x `height` pixels, straight RGBA, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 4]>,
}

/// Draws `panel` as `look` has it, fully opaque (`bg_alpha = 255`).
fn raster(panel: &Panel, look: Look) -> Picture {
    raster_with_alpha(panel, look, 255)
}

/// Draws `panel` as `look` has it, scaling panel background and border alpha to
/// `bg_alpha` while compositing text, frametime bars, and VRAM meters at full
/// opacity (`255`) using associative Porter-Duff source-over so text stays
/// sharp and halo-free at every opacity level.
fn raster_with_alpha(panel: &Panel, look: Look, bg_alpha: u8) -> Picture {
    let p = palette();
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let rgba = |c: [u8; 3], a: u8| [c[0], c[1], c[2], a];
    let mut pixels = vec![rgba(p.bg, bg_alpha); (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 4]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        let border = rgba(p.border_strong, bg_alpha);
        fill(0, 0, width, one, border);
        fill(0, height - one, width, height, border);
        fill(0, 0, one, height, border);
        fill(width - one, 0, width, height, border);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => {
                fill(one, y0, width - one, y1, rgba(p.bg_elevated, bg_alpha));
                fill(one, y1.saturating_sub(one), width - one, y1, rgba(p.border, bg_alpha));
            }
            Band::Selected | Band::Slider { selected: true, .. } => {
                let left = px(look.margin / 2);
                let right = width.saturating_sub(left);
                fill(left, y0, right, y1, rgba(p.selected_band(), bg_alpha));
                fill(left, y0, left + px(3).max(1), y1, rgba(p.accent, 255));
            }
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, rgba(p.border, bg_alpha));
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, rgba(p.border, bg_alpha));
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), rgba(tone(tone_of), 255));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, rgba(p.surface, bg_alpha));
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, rgba(colour, 255));
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, rgba(p.fg, 255));
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head | Band::Slider { selected: false, .. } => {}
        }
        if let Band::Slider { start, end, mark, .. } = row.band {
            let edge = |col| px(look.margin + u32::from(col) * CELL_W);
            let (left, right) = (edge(start), edge(end));
            let mid = y + rh / 2;
            fill(left, px(mid - 2), right, px(mid + 2), rgba(p.border_strong, bg_alpha));
            let x = left + (u64::from(right.saturating_sub(left)) * u64::from(mark) / u64::from(u16::MAX)) as u32;
            fill(left, px(mid - 2), x, px(mid + 2), rgba(p.accent, 255));
            fill(x.saturating_sub(px(3)), px(mid - 8), x + px(3), px(mid + 8), rgba(p.fg, 255));
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), tone(span.tone)));
        }
        y += rh;
    }
    if look.border {
        let stripe = px(2).max(1);
        fill(one, one, width.saturating_sub(one), (one + stripe).min(height), rgba(p.accent, bg_alpha));
    }
    for (column, top, big, text, colour) in texts {
        for (i, c) in text.chars().enumerate() {
            let column = column + i as u32 * big;
            if column + big > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                continue;
            }
            let glyph = font::glyph(c);
            let left = look.margin + column * CELL_W + big;
            // The picture's pixels for one of the glyph's.
            let k = look.scale * big as f32;
            let (x0, y0) = (px(left), px(top));
            // Sampling below uses the rounded origin. Rounding the far
            // edge separately can lose the final partial column or row.
            let x1 = (x0 + (glyph[0].len() as f32 * k).ceil() as u32).min(width);
            let y1 = (y0 + (GLYPH_H as f32 * k).ceil() as u32).min(height);
            for y in y0..y1 {
                let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                for x in x0..x1 {
                    let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                    let mut cover = 0.0f32;
                    for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                        let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                        for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                            if glyph[gy][gx] {
                                cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                            }
                        }
                    }
                    let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        let at = (y * width + x) as usize;
                        let under = pixels[at];
                        if under[3] == 255 {
                            pixels[at] = [
                                (f32::from(under[0]) + (f32::from(colour[0]) - f32::from(under[0])) * cover).round() as u8,
                                (f32::from(under[1]) + (f32::from(colour[1]) - f32::from(under[1])) * cover).round() as u8,
                                (f32::from(under[2]) + (f32::from(colour[2]) - f32::from(under[2])) * cover).round() as u8,
                                255,
                            ];
                        } else {
                            // Porter-Duff source-over: opaque glyph (alpha = cover) over translucent background.
                            let dst_a = f32::from(under[3]) / 255.0;
                            let out_a = (cover + dst_a * (1.0 - cover)).clamp(0.0, 1.0);
                            let inv_out = if out_a > 1e-6 { 1.0 / out_a } else { 0.0 };
                            let blend_ch = |fg: u8, bg: u8| {
                                let premul = f32::from(fg) * cover + f32::from(bg) * dst_a * (1.0 - cover);
                                (premul * inv_out).round().clamp(0.0, 255.0) as u8
                            };
                            pixels[at] = [
                                blend_ch(colour[0], under[0]),
                                blend_ch(colour[1], under[1]),
                                blend_ch(colour[2], under[2]),
                                (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
                            ];
                        }
                    }
                }
            }
        }
    }
    Picture {
        width,
        height,
        pixels,
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Exercise a non-PQ upload without a live HDR output or worker snapshot.
///
/// # Safety
/// The destination and row pitch must satisfy `encode_with_white`.
#[cfg(test)]
unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    // SAFETY: the caller provides the same writable rows.
    unsafe { encode_with_white(picture, texel, to, pitch, None) };
}

#[cfg(test)]
#[test]
fn sdr_ten_bit_overlay_uses_display_values_without_a_pq_snapshot() {
    let picture = Picture { width: 1, height: 1, pixels: vec![[255, 128, 0, 255]] };
    let mut word = 0u32;
    // SAFETY: one writable R10G10B10A2 texel.
    unsafe { encode(&picture, Texel::Rgb10a2, std::ptr::from_mut(&mut word).cast(), 4) };
    assert_eq!(word, 1023 | (513 << 10) | (3 << 30));
}

#[cfg(test)]
#[test]
fn float_overlay_table_matches_each_display_value() {
    let picture = Picture { width: 256, height: 1, pixels: (0..=u8::MAX).map(|v| [v, v, v, 255]).collect() };
    let mut output = [[0u16; 4]; 256];
    // SAFETY: one tightly packed row of 256 RGBA16F texels.
    unsafe { encode(&picture, Texel::Rgba16f, output.as_mut_ptr().cast(), 256 * 8) };
    for v in 0..=u8::MAX {
        let c = f32::from(v) / 255.0;
        let linear = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let channel = half(linear);
        assert_eq!(output[v as usize], [channel, channel, channel, half(1.0)]);
    }
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one. HDR10 uploads use the paper white bits
/// captured with the output, including when a worker draws the panel later.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode_with_white(
    picture: &Picture,
    texel: Texel,
    to: *mut u8,
    pitch: usize,
    pq_white: Option<u32>,
) {
    let pq = (texel == Texel::Rgb10a2)
        .then_some(pq_white)
        .flatten()
        .map(f32::from_bits);
    let mut pq_cache: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
    let mut palette = [None; 256];
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // Only 256 display values can occur in an overlay channel.
    static TABLE: OnceLock<[u16; 256]> = OnceLock::new();
    let linear = (texel == Texel::Rgba16f).then(|| {
        TABLE.get_or_init(|| std::array::from_fn(|i| half(linear(i as u8))))
    });
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        if let Some(white) = pq {
            // Track the last colour without scanning ahead. Keep one slot per red
            // value for alternating colours, and check the full key on collisions.
            let mut last = None;
            for (x, &[r, g, b, _]) in row.iter().enumerate() {
                let rgb = [r, g, b];
                let word = match last {
                    Some((prev, word)) if prev == rgb => word,
                    _ => {
                        let word = cached_word(&mut palette, rgb, || {
                            *pq_cache.entry(rgb).or_insert_with(|| crate::hdr::pq_word(rgb, white))
                        });
                        last = Some((rgb, word));
                        word
                    }
                };
                // SAFETY: x is within the row, including for unaligned pitches.
                unsafe { out.add(4 * x).cast::<u32>().write_unaligned(word) };
            }
            continue;
        }
        for (x, &[r, g, b, _]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let lut = linear.expect("float output has a channel table");
                        let v = [lut[r as usize], lut[g as usize], lut[b as usize], half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

fn cached_word(
    palette: &mut [Option<([u8; 3], u32)>; 256],
    rgb: [u8; 3],
    lookup: impl FnOnce() -> u32,
) -> u32 {
    let slot = &mut palette[rgb[0] as usize];
    if let Some((key, word)) = *slot
        && key == rgb
    {
        return word;
    }
    let word = lookup();
    *slot = Some((rgb, word));
    word
}

#[cfg(test)]
#[test]
fn hdr_palette_checks_all_channels_on_collisions() {
    let mut palette = [None; 256];
    let a = [5, 6, 7];
    let b = [5, 6, 8];
    assert_eq!(cached_word(&mut palette, a, || 1), 1);
    assert_eq!(cached_word(&mut palette, a, || panic!()), 1);
    assert_eq!(cached_word(&mut palette, b, || 2), 2);
    assert_eq!(cached_word(&mut palette, a, || 1), 1);
}

#[cfg(test)]
#[test]
fn hdr_ten_bit_encode_handles_runs_and_red_channel_collisions() {
    let pixels = vec![[5, 6, 7, 255], [5, 6, 7, 128], [5, 6, 8, 255], [5, 6, 7, 255]];
    let picture = Picture { width: 4, height: 1, pixels };
    let mut words = [0u32; 4];
    // SAFETY: four writable R10G10B10A2 texels.
    unsafe {
        encode_with_white(
            &picture,
            Texel::Rgb10a2,
            words.as_mut_ptr().cast(),
            16,
            Some(203.0f32.to_bits()),
        );
    }
    let w_a = crate::hdr::pq_word([5, 6, 7], 203.0);
    let w_b = crate::hdr::pq_word([5, 6, 8], 203.0);
    assert_eq!(words, [w_a, w_a, w_b, w_a]);
}

/// Snapshot the new panel under the same lock as its generation. Fitting,
/// rasterizing and uploading all happen after releasing the lock.
fn changed_panel(place: Place, drawn: u64) -> Option<(u64, Panel)> {
    let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
    let (number, panel) = panel.as_ref()?;
    (*number != drawn).then(|| (*number, panel.clone()))
}

pub(crate) use copy::record;
use copy::{Output as CornerOutput, Prepared, prepare_corner};

/// The copy / alpha-blended composition of drawn panels into the back buffer (D3D12).
mod copy {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{
        CornerPos, DRAW_ORDER, Look, PLACES, Panel, Picture, Place, SLOTS, Texel, changed_panel,
        encode_with_white, opacity_to_alpha, perf, raster, raster_with_alpha, scale, size,
    };

    const BLEND_SOURCE: &str = r#"
ByteAddressBuffer pixels : register(t0);
cbuffer Params : register(b0) {
    uint origin_x;
    uint origin_y;
    uint panel_w;
    uint panel_h;
    float paper_white_nits;
    uint flags;
};
struct VertexOut {
    float4 pos : SV_Position;
};
VertexOut vs_main(uint id : SV_VertexID) {
    VertexOut o;
    float2 uv = float2(float(id & 1u), float(id >> 1u)) * 2.0;
    o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return o;
}
float3 srgb_to_linear(float3 c) {
    float3 lo = c / 12.92;
    float3 hi = pow(saturate((c + 0.055) / 1.055), 2.4);
    return lerp(hi, lo, step(c, float3(0.04045, 0.04045, 0.04045)));
}
float3 linear_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
float4 ps_main(VertexOut v) : SV_Target {
    int px = clamp(int(v.pos.x) - int(origin_x), 0, int(panel_w) - 1);
    int py = clamp(int(v.pos.y) - int(origin_y), 0, int(panel_h) - 1);
    uint packed = pixels.Load((uint(py) * panel_w + uint(px)) * 4u);
    float3 rgb = float3(
        float(packed & 0xFFu) / 255.0,
        float((packed >> 8u) & 0xFFu) / 255.0,
        float((packed >> 16u) & 0xFFu) / 255.0
    );
    float a = float((packed >> 24u) & 0xFFu) / 255.0;
    if ((flags & 2u) != 0u) {
        float3 lin709 = srgb_to_linear(rgb);
        float3 lin2020 = float3(
            0.6274039 * lin709.r + 0.3292830 * lin709.g + 0.0433131 * lin709.b,
            0.0690973 * lin709.r + 0.9195404 * lin709.g + 0.0113623 * lin709.b,
            0.0163914 * lin709.r + 0.0880133 * lin709.g + 0.8955953 * lin709.b
        );
        rgb = linear_to_pq(lin2020 * paper_white_nits);
    } else if ((flags & 1u) != 0u) {
        rgb = srgb_to_linear(rgb);
    }
    return float4(rgb * a, a);
}
"#;

    /// Alpha-blended overlay pass reading straight RGBA pixels directly from
    /// an upload buffer via a Root SRV (`ByteAddressBuffer`). No descriptor
    /// heap is required and one PSO is cached per back-buffer format.
    struct BlendPass {
        root: ID3D12RootSignature,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }

    // SAFETY: D3D12 root signatures and pipeline states are free-threaded.
    unsafe impl Send for BlendPass {}
    // SAFETY: as above.
    unsafe impl Sync for BlendPass {}

    fn blend_pass(device: &ID3D12Device) -> Option<&'static BlendPass> {
        static PASS: OnceLock<Option<BlendPass>> = OnceLock::new();
        PASS.get_or_init(|| match BlendPass::new(device) {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::warn!(error = %e, "overlay blend pass unavailable; falling back to opaque overlay");
                None
            }
        })
        .as_ref()
    }

    impl BlendPass {
        fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
            let params = [
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Descriptor: D3D12_ROOT_DESCRIPTOR {
                            ShaderRegister: 0,
                            RegisterSpace: 0,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: 0,
                            Num32BitValues: 6,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            };
            // SAFETY: valid root signature description and live device.
            unsafe {
                let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
                D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
                let blob = blob.ok_or_else(windows::core::Error::empty)?;
                let bytes = std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast::<u8>(),
                    blob.GetBufferSize(),
                );
                let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
                Ok(Self {
                    root,
                    made: Mutex::default(),
                })
            }
        }

        fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
            let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, pso)) = made.iter().find(|m| m.0 == format.0) {
                return pso.clone();
            }
            let pso = match self.make(device, format) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!(error = %e, format = format.0, "overlay blend pipeline failed");
                    None
                }
            };
            made.push((format.0, pso.clone()));
            pso
        }

        fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
            use windows::core::s;
            let vs = crate::host::compile(BLEND_SOURCE, s!("vs_main"), s!("vs_5_1"))?;
            let ps = crate::host::compile(BLEND_SOURCE, s!("ps_main"), s!("ps_5_1"))?;
            let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            };
            let mut blending = D3D12_BLEND_DESC::default();
            blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D12_BLEND_ONE,
                DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D12_BLEND_OP_ADD,
                SrcBlendAlpha: D3D12_BLEND_ONE,
                DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D12_BLEND_OP_ADD,
                LogicOp: D3D12_LOGIC_OP_NOOP,
                RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
                ..Default::default()
            };
            let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
            targets[0] = format;
            // SAFETY: valid pipeline state description pointing to live bytecode.
            unsafe {
                let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&self.root),
                    VS: code(&vs),
                    PS: code(&ps),
                    BlendState: blending,
                    SampleMask: u32::MAX,
                    RasterizerState: D3D12_RASTERIZER_DESC {
                        FillMode: D3D12_FILL_MODE_SOLID,
                        CullMode: D3D12_CULL_MODE_NONE,
                        DepthClipEnable: true.into(),
                        ..Default::default()
                    },
                    PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                    NumRenderTargets: 1,
                    RTVFormats: targets,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                device.CreateGraphicsPipelineState(&desc)
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn draw(
            &self,
            host: &crate::host::Host,
            list: &ID3D12GraphicsCommandList,
            back: &ID3D12Resource,
            format: DXGI_FORMAT,
            texel: Texel,
            buffer: &ID3D12Resource,
            x: u32,
            y: u32,
            panel_w: u32,
            panel_h: u32,
        ) -> bool {
            let Some(pipeline) = self.pipeline(&host.device, format) else {
                return false;
            };
            let target = host.rtv(0, Some(back), None);
            let flags: u32 = if texel == Texel::Rgb10a2 && crate::hdr::hdr_active() {
                2
            } else if texel == Texel::Rgba16f {
                1
            } else {
                0
            };
            let constants = [
                x,
                y,
                panel_w,
                panel_h,
                crate::hdr::paper_white().to_bits(),
                flags,
            ];
            // SAFETY: open command list, `back` is in RENDER_TARGET, upload `buffer` is in GENERIC_READ.
            unsafe {
                list.SetGraphicsRootSignature(&self.root);
                list.SetPipelineState(&pipeline);
                list.SetGraphicsRootShaderResourceView(0, buffer.GetGPUVirtualAddress());
                list.SetGraphicsRoot32BitConstants(
                    1,
                    constants.len() as u32,
                    constants.as_ptr().cast(),
                    0,
                );
                list.OMSetRenderTargets(1, Some(&target), false, None);
                list.RSSetViewports(&[D3D12_VIEWPORT {
                    TopLeftX: x as f32,
                    TopLeftY: y as f32,
                    Width: panel_w as f32,
                    Height: panel_h as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]);
                list.RSSetScissorRects(&[RECT {
                    left: x as i32,
                    top: y as i32,
                    right: (x + panel_w) as i32,
                    bottom: (y + panel_h) as i32,
                }]);
                list.IASetPrimitiveTopology(
                    windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4),
                );
                list.DrawInstanced(3, 1, 0, 0);
            }
            true
        }
    }

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format (or tightly packed RGBA for alpha blending), for
    /// one output, and the number of the panel in it.
    struct Drawn {
        output: Output,
        panel: Option<Prepared>,
        number: u64,
    }

    /// Both drawing paths key their uploads by the same snapshot. A size,
    /// opacity, or HDR paper white change invalidates uploads appropriately.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct Output {
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        panel_percent: Option<u32>,
        panel_opacity: Option<u32>,
        pq_white: Option<u32>,
    }

    impl Output {
        #[cfg(test)]
        fn new(place: Place, width: u32, height: u32, format: DXGI_FORMAT) -> Self {
            let hdr_white = (format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active())
                .then(crate::hdr::paper_white);
            Self::with_hdr_white(place, width, height, format, hdr_white)
        }

        fn with_hdr_white(
            place: Place,
            width: u32,
            height: u32,
            format: DXGI_FORMAT,
            hdr_white: Option<f32>,
        ) -> Self {
            let panel_percent = (place == Place::Corner).then(super::panel_scale);
            let panel_opacity = (place == Place::Corner).then(super::panel_opacity);
            let pq_white = if format == DXGI_FORMAT_R10G10B10A2_UNORM {
                hdr_white.map(f32::to_bits)
            } else {
                None
            };
            Self {
                width,
                height,
                format,
                panel_percent,
                panel_opacity,
                pq_white,
            }
        }
    }

    #[derive(Clone)]
    enum PreparedKind {
        Copy {
            buffer: ID3D12Resource,
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        },
        Blend {
            buffer: ID3D12Resource,
            width: u32,
            height: u32,
        },
    }

    #[derive(Clone)]
    pub(super) struct Prepared {
        kind: PreparedKind,
        inset: u32,
    }

    impl Prepared {
        fn width(&self) -> u32 {
            match &self.kind {
                PreparedKind::Copy { footprint, .. } => footprint.Footprint.Width,
                PreparedKind::Blend { width, .. } => *width,
            }
        }

        fn height(&self) -> u32 {
            match &self.kind {
                PreparedKind::Copy { footprint, .. } => footprint.Footprint.Height,
                PreparedKind::Blend { height, .. } => *height,
            }
        }
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// Account for monitor DPI and stretching the back buffer into the
    /// window. Keep the original eighths at 100%. Sixteenths give exact
    /// 75% and 125% steps at 96 DPI.
    fn scale_for(dpi: u32, client_height: u32, back_height: u32, percent: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
        let asked = percent as f32 / 100.0;
        let steps = if percent == 100 { 8.0 } else { 16.0 };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * asked * steps).round() / steps).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 5] = [const { Mutex::new(None) }; 5];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    fn corner_look(panel: &Panel, output: Output) -> Option<Look> {
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, output.height));
        fit_corner(panel, output, dpi, client_height)
    }

    fn fit_corner(panel: &Panel, output: Output, dpi: u32, client_height: u32) -> Option<Look> {
        let Output { width, height, panel_percent, .. } = output;
        let at = |percent| scale_for(dpi, client_height, height, percent);
        let mut look = Look::corner(at(panel_percent.unwrap_or(100)));
        let (w, h) = size(panel, &look);
        let fits = |look: Look| {
            look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height
        };
        if fits(look) {
            return Some(look);
        }

        // Only F9 can shrink. Try smaller presets first, then take smaller
        // steps for tall panels on small outputs at high desktop DPI.
        let requested = panel_percent?;
        for percent in [150, 125, 100, 75] {
            if percent < requested {
                look = Look::corner(at(percent));
                if fits(look) {
                    return Some(look);
                }
            }
        }
        while look.scale > 0.5 {
            look.scale -= 1.0 / 16.0;
            if fits(look) {
                return Some(look);
            }
        }
        None
    }

    fn prepare_opaque(
        host: &crate::host::Host,
        picture: &Picture,
        output: Output,
        texel: Texel,
        inset: u32,
    ) -> Option<Prepared> {
        let pitch = (u64::from(picture.width) * texel.bytes() as u64)
            .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
        let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: output.format,
                Width: picture.width,
                Height: picture.height,
                Depth: 1,
                RowPitch: pitch as u32,
            },
        };
        // SAFETY: the new mapped buffer holds pitch bytes for each row.
        unsafe { encode_with_white(picture, texel, data, pitch as usize, output.pq_white) };
        Some(Prepared {
            kind: PreparedKind::Copy { buffer, footprint },
            inset,
        })
    }

    fn prepare_blended(
        host: &crate::host::Host,
        picture: &Picture,
        inset: u32,
    ) -> Option<Prepared> {
        let byte_len = u64::from(picture.width) * u64::from(picture.height) * 4;
        let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, byte_len)?;
        // SAFETY: `data` is writable for `byte_len` bytes (`picture.pixels.len() * 4`).
        unsafe {
            std::ptr::copy_nonoverlapping(
                picture.pixels.as_ptr().cast::<u8>(),
                data,
                byte_len as usize,
            );
        }
        Some(Prepared {
            kind: PreparedKind::Blend {
                buffer,
                width: picture.width,
                height: picture.height,
            },
            inset,
        })
    }

    fn prepare_for_opacity(
        host: &crate::host::Host,
        panel: &Panel,
        look: Look,
        output: Output,
        texel: Texel,
        inset: u32,
    ) -> Option<Prepared> {
        let bg_alpha = output.panel_opacity.map_or(255, opacity_to_alpha);
        if bg_alpha < 255 && blend_pass(&host.device).is_some() {
            let picture = raster_with_alpha(panel, look, bg_alpha);
            prepare_blended(host, &picture, inset)
        } else {
            let picture = raster(panel, look);
            prepare_opaque(host, &picture, output, texel, inset)
        }
    }

    pub(super) fn prepare_corner(panel: &Panel, output: Output) -> Option<Prepared> {
        let host = crate::host::host()?;
        let look = corner_look(panel, output)?;
        prepare_for_opacity(
            host,
            panel,
            look,
            output,
            texel(output.format)?,
            look.px(CORNER_INSET),
        )
    }

    fn rects_overlap(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> bool {
        a.0 < b.0.saturating_add(b.2)
            && a.0.saturating_add(a.2) > b.0
            && a.1 < b.1.saturating_add(b.3)
            && a.1.saturating_add(a.3) > b.1
    }

    /// Computes the `(x, y)` origin for `place`, supporting all 4 corners for
    /// `Place::Corner` and nudging cleanly out of the way if `Place::Corner`
    /// would collide with an active `Place::Top` banner or `Place::Toast`.
    fn place_origin(
        place: Place,
        corner_pos: CornerPos,
        output: (u32, u32),
        panel: (u32, u32),
        inset: u32,
        top_rect: Option<(u32, u32, u32, u32)>,
        toast_rect: Option<(u32, u32, u32, u32)>,
    ) -> Option<(u32, u32)> {
        let (width, height) = output;
        let (pw, ph) = panel;
        if pw == 0 || ph == 0 || pw + inset > width || ph + inset > height {
            return None;
        }
        let (x, mut y) = match place {
            Place::Middle => ((width - pw) / 2, (height - ph) / 2),
            Place::Top => ((width - pw) / 2, inset),
            Place::Toast => ((width - pw) / 2, height - ph - inset),
            Place::Coop => match corner_pos {
                CornerPos::TopRight => (inset, inset),
                _ => (width - pw - inset, inset),
            },
            Place::Corner => match corner_pos {
                CornerPos::TopLeft => (inset, inset),
                CornerPos::TopRight => (width - pw - inset, inset),
                CornerPos::BottomLeft => (inset, height - ph - inset),
                CornerPos::BottomRight => (width - pw - inset, height - ph - inset),
            },
        };
        if place == Place::Corner {
            match corner_pos {
                CornerPos::TopLeft | CornerPos::TopRight => {
                    if let Some(top) = top_rect
                        && rects_overlap((x, y, pw, ph), top)
                    {
                        let shifted = top.1.saturating_add(top.3).saturating_add(inset);
                        if shifted.saturating_add(ph).saturating_add(inset) <= height {
                            y = shifted;
                        }
                    }
                }
                CornerPos::BottomLeft | CornerPos::BottomRight => {
                    if let Some(toast) = toast_rect
                        && rects_overlap((x, y, pw, ph), toast)
                        && let Some(shifted) = toast.1.checked_sub(ph.saturating_add(inset))
                        && shifted >= inset
                    {
                        y = shifted;
                    }
                }
            }
        }
        (x.saturating_add(pw) <= width && y.saturating_add(ph) <= height).then_some((x, y))
    }

    fn resolve_place(
        host: &crate::host::Host,
        output: Output,
        texel: Texel,
        place: Place,
    ) -> Option<Prepared> {
        if place == Place::Corner && perf::off_present() {
            return perf::drawn(output);
        }
        let Output { width, height, .. } = output;
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, panel: None, number: 0 });
        let look_of = |panel: &Panel| match place {
            Place::Middle => {
                let s = scale(panel, width, height);
                (s > 0).then(|| Look::menu(s))
            }
            Place::Corner | Place::Top | Place::Toast | Place::Coop => corner_look(panel, output),
        };
        if let Some((number, panel)) = changed_panel(place, d.number) {
            // An unrenderable replacement must not freeze the old panel.
            // Keep retrying transient upload failures on the next present.
            d.panel = None;
            let look = look_of(&panel)?;
            let inset = if place == Place::Middle { 0 } else { look.px(CORNER_INSET) };
            d.panel = Some(prepare_for_opacity(
                host,
                &panel,
                look,
                output,
                texel,
                inset,
            )?);
            d.number = number;
        }
        d.panel.clone()
    }

    /// Records into `list` all currently shown overlay panels onto `back`
    /// (`width` x `height` of `format`), transitioning `state` cleanly between
    /// `COPY_DEST` (opaque panels) and `RENDER_TARGET` (translucent F9 panel).
    /// Returns the upload buffers referenced so the caller keeps them alive
    /// until the command list completes; `None` if nothing was recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        state: &mut D3D12_RESOURCE_STATES,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        super::expire_timed_toast_at(std::time::Instant::now());
        let texel = texel(format)?;
        // All panels in this present share one snapshot, even during a live adjustment.
        let hdr_white = crate::hdr::hdr_active().then(crate::hdr::paper_white);
        let mut ready: [Option<Prepared>; 5] = [None, None, None, None, None];
        for place in PLACES {
            if SLOTS[place as usize].shown.load(std::sync::atomic::Ordering::Acquire) {
                let output = Output::with_hdr_white(place, width, height, format, hdr_white);
                ready[place as usize] = resolve_place(host, output, texel, place);
            }
        }
        let corner_pos = super::panel_pos();
        let top_rect = ready[Place::Top as usize].as_ref().and_then(|p| {
            let (pw, ph) = (p.width(), p.height());
            place_origin(Place::Top, corner_pos, (width, height), (pw, ph), p.inset, None, None)
                .map(|(x, y)| (x, y, pw, ph))
        });
        let toast_rect = ready[Place::Toast as usize].as_ref().and_then(|p| {
            let (pw, ph) = (p.width(), p.height());
            place_origin(Place::Toast, corner_pos, (width, height), (pw, ph), p.inset, None, None)
                .map(|(x, y)| (x, y, pw, ph))
        });
        let mut buffers: Vec<ID3D12Resource> = Vec::new();
        for place in DRAW_ORDER {
            let Some(prepared) = ready[place as usize].as_ref() else {
                continue;
            };
            let (pw, ph) = (prepared.width(), prepared.height());
            let Some((x, y)) = place_origin(
                place,
                corner_pos,
                (width, height),
                (pw, ph),
                prepared.inset,
                top_rect,
                toast_rect,
            ) else {
                continue;
            };
            if let Some(buf) = record_prepared(host, list, back, state, format, texel, x, y, prepared) {
                buffers.push(buf);
            }
        }
        (!buffers.is_empty()).then_some(buffers)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_prepared(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        state: &mut D3D12_RESOURCE_STATES,
        format: DXGI_FORMAT,
        texel: Texel,
        x: u32,
        y: u32,
        panel: &Prepared,
    ) -> Option<ID3D12Resource> {
        let transition_to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
            if *state != next {
                // SAFETY: open command list and live `back` resource in `*state`.
                unsafe {
                    list.ResourceBarrier(&[crate::host::transition(back, *state, next)]);
                }
                *state = next;
            }
        };
        match &panel.kind {
            PreparedKind::Copy { buffer, footprint } => {
                transition_to(state, D3D12_RESOURCE_STATE_COPY_DEST);
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: a borrowed pointer the location never releases.
                    pResource: unsafe { std::mem::transmute_copy(buffer) },
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: as above.
                    pResource: unsafe { std::mem::transmute_copy(back) },
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                // SAFETY: an open list; the back buffer is a copy destination and
                // holds the footprint at (x, y); the caller keeps the buffer until
                // the list has run.
                unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
                Some(buffer.clone())
            }
            PreparedKind::Blend { buffer, width, height } => {
                let pass = blend_pass(&host.device)?;
                transition_to(state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                pass.draw(host, list, back, format, texel, buffer, x, y, *width, *height)
                    .then(|| buffer.clone())
            }
        }
    }

    #[cfg(test)]
    mod panel_scale_tests {
        use super::super::{
            Band, CornerPos, DEFAULT_PANEL_OPACITY, Row, Span, Tone, ask_panel_opacity,
            ask_panel_pos, ask_panel_scale, opacity_to_alpha, panel_opacity, panel_pos,
            panel_scale, parse_panel_opacity,
        };
        use super::*;

        #[test]
        fn panel_scale_preserves_default_rounding_and_accounts_for_desktop_scale() {
            for (percent, expected) in [(75, 0.5625), (100, 0.75), (125, 0.9375), (150, 1.125), (200, 1.5)] {
                assert_eq!(scale_for(96, 1080, 1080, percent), expected);
            }
            assert_eq!(scale_for(120, 1080, 1080, 100), 1.0);
            assert_eq!(scale_for(144, 2160, 2160, 200), 2.25);
            assert_eq!(scale_for(144, 2160, 1080, 200), 1.125);
            assert_eq!(scale_for(96, 2160, 720, 75), 0.5);
            assert_eq!(scale_for(96, 0, 720, 100), 0.75);
        }

        #[test]
        fn only_f9_uploads_are_invalidated_by_a_panel_scale_or_opacity_change() {
            ask_panel_scale(100);
            ask_panel_opacity(DEFAULT_PANEL_OPACITY);
            let output = |place| Output::new(place, 1920, 1080, DXGI_FORMAT_R8G8B8A8_UNORM);
            let original = PLACES.map(output);
            assert_eq!(panel_scale(), 100);
            assert_eq!(panel_opacity(), DEFAULT_PANEL_OPACITY);
            for (asked, kept) in [(50, 75), (75, 75), (125, 125), (200, 200), (900, 200), (100, 100)] {
                ask_panel_scale(asked);
                let [menu, corner, banner, toast, coop] = PLACES.map(output);
                assert_eq!(corner.panel_percent, Some(kept));
                assert_eq!(corner == original[1], kept == 100);
                assert_eq!(menu, original[0]);
                assert_eq!(banner, original[2]);
                assert_eq!(toast, original[3]);
                assert_eq!(coop, original[4]);
            }
            for (asked, kept) in [(10, 25), (25, 25), (60, 60), (100, 100), (250, 100), (85, 85)] {
                ask_panel_opacity(asked);
                let [menu, corner, banner, toast, coop] = PLACES.map(output);
                assert_eq!(corner.panel_opacity, Some(kept));
                assert_eq!(corner == original[1], kept == DEFAULT_PANEL_OPACITY);
                assert_eq!(menu, original[0]);
                assert_eq!(banner, original[2]);
                assert_eq!(toast, original[3]);
                assert_eq!(coop, original[4]);
            }
        }

        #[test]
        fn corner_positions_clamp_and_avoid_toast_and_pipeline_banner() {
            let out = (1920, 1080);
            let panel = (300, 200);
            let inset = 12;
            assert_eq!(
                place_origin(Place::Corner, CornerPos::TopLeft, out, panel, inset, None, None),
                Some((12, 12))
            );
            assert_eq!(
                place_origin(Place::Corner, CornerPos::TopRight, out, panel, inset, None, None),
                Some((1920 - 300 - 12, 12))
            );
            assert_eq!(
                place_origin(Place::Corner, CornerPos::BottomLeft, out, panel, inset, None, None),
                Some((12, 1080 - 200 - 12))
            );
            assert_eq!(
                place_origin(Place::Corner, CornerPos::BottomRight, out, panel, inset, None, None),
                Some((1920 - 300 - 12, 1080 - 200 - 12))
            );

            // Wide toast on 1080p does NOT collide horizontally with a 300px corner panel -> stays pinned to bottom.
            let toast_1080 = Some((660, 990, 600, 78));
            assert_eq!(
                place_origin(Place::Corner, CornerPos::BottomLeft, out, panel, inset, None, toast_1080),
                Some((12, 1080 - 200 - 12))
            );
            assert_eq!(
                place_origin(Place::Corner, CornerPos::BottomRight, out, panel, inset, None, toast_1080),
                Some((1920 - 300 - 12, 1080 - 200 - 12))
            );

            // Narrow 720p with large F9 panel + wide toast -> lifts F9 cleanly above toast without overlapping!
            let narrow = (1280, 720);
            let wide_f9 = (460, 260);
            let toast_720 = (320, 620, 640, 88);
            for pos in [CornerPos::BottomLeft, CornerPos::BottomRight] {
                let (x, y) =
                    place_origin(Place::Corner, pos, narrow, wide_f9, inset, None, Some(toast_720)).unwrap();
                assert!(!rects_overlap((x, y, wide_f9.0, wide_f9.1), toast_720));
                assert_eq!(y, 620 - 260 - inset);
            }

            // Narrow 720p with large F9 panel + top pipeline banner -> shifts F9 cleanly below banner!
            let top_720 = (400, 12, 480, 56);
            for pos in [CornerPos::TopLeft, CornerPos::TopRight] {
                let (x, y) =
                    place_origin(Place::Corner, pos, narrow, wide_f9, inset, Some(top_720), None).unwrap();
                assert!(!rects_overlap((x, y, wide_f9.0, wide_f9.1), top_720));
                assert_eq!(y, 12 + 56 + inset);
            }

            // Oversized panel that exceeds output returns None cleanly.
            assert_eq!(
                place_origin(Place::Coop, CornerPos::TopLeft, out, panel, inset, None, None),
                Some((1920 - 300 - 12, 12))
            );
            assert_eq!(
                place_origin(Place::Coop, CornerPos::TopRight, out, panel, inset, None, None),
                Some((12, 12))
            );
            assert_eq!(place_origin(Place::Corner, CornerPos::BottomRight, (200, 200), (200, 100), 12, None, None), None);
        }

        #[test]
        fn opacity_parsing_and_alpha_scaling_keep_text_opaque() {
            for (raw, expected) in [
                ("25", Some(25)),
                (" 25% ", Some(25)),
                ("85", Some(85)),
                ("85%", Some(85)),
                ("100", Some(100)),
                ("100%", Some(100)),
                ("24", None),
                ("0", None),
                ("101", None),
                ("-10", None),
                ("abc", None),
                ("", None),
            ] {
                assert_eq!(parse_panel_opacity(raw), expected, "{raw}");
            }
            assert_eq!(opacity_to_alpha(25), 64);
            assert_eq!(opacity_to_alpha(85), 217);
            assert_eq!(opacity_to_alpha(100), 255);

            // Rasterize a panel at 40% opacity: background & border get scaled alpha,
            // while solid glyph interiors remain fully opaque (255).
            let bg_alpha = opacity_to_alpha(40);
            assert_eq!(bg_alpha, 102);
            let panel = Panel {
                columns: 8,
                rows: vec![Row {
                    band: Band::Plain,
                    spans: vec![Span { column: 0, text: "888".into(), tone: Tone::Heading }],
                }],
            };
            let image = raster_with_alpha(&panel, Look::corner(1.0), bg_alpha);
            // Corner pixel (border) and inner blank pixel use bg_alpha.
            assert_eq!(image.pixels[0][3], bg_alpha);
            let blank_px = image.pixels[((image.height - 2) * image.width + image.width - 2) as usize];
            assert_eq!(blank_px[3], bg_alpha);
            // Glyph pixels reach full opacity (255) for sharp readability.
            assert!(image.pixels.iter().any(|px| px[3] == 255));
        }

        #[test]
        fn corner_pos_parses_all_canonical_and_alias_names() {
            assert_eq!(CornerPos::parse("top-left"), Some(CornerPos::TopLeft));
            assert_eq!(CornerPos::parse(" TOP-RIGHT "), Some(CornerPos::TopRight));
            assert_eq!(CornerPos::parse("bottom-left"), Some(CornerPos::BottomLeft));
            assert_eq!(CornerPos::parse("Bottom-Right"), Some(CornerPos::BottomRight));
            assert_eq!(CornerPos::parse("bottom_right"), Some(CornerPos::BottomRight));
            assert_eq!(CornerPos::parse("center"), None);
            assert_eq!(CornerPos::parse(""), None);

            for pos in CornerPos::ALL {
                assert_eq!(CornerPos::parse(pos.as_str()), Some(pos));
                ask_panel_pos(pos);
                assert_eq!(panel_pos(), pos);
            }
            ask_panel_pos(CornerPos::TopLeft);
        }

        #[test]
        fn draw_order_paints_f9_before_f10_menu() {
            assert_eq!(DRAW_ORDER[0], Place::Corner);
            assert_eq!(*DRAW_ORDER.last().unwrap(), Place::Middle);
            assert_eq!(DRAW_ORDER.len(), PLACES.len());
        }

        #[test]
        fn blend_hlsl_shaders_compile_cleanly() {
            use windows::core::s;
            let vs = crate::host::compile(BLEND_SOURCE, s!("vs_main"), s!("vs_5_1")).unwrap();
            let ps = crate::host::compile(BLEND_SOURCE, s!("ps_main"), s!("ps_5_1")).unwrap();
            assert!(!vs.is_empty() && !ps.is_empty());
        }

        #[test]
        fn paper_white_rekeys_all_hdr10_panels_only() {
            for place in PLACES {
                let output = |format, white| Output::with_hdr_white(place, 1920, 1080, format, white);
                let hdr = |white| output(DXGI_FORMAT_R10G10B10A2_UNORM, white);
                let old = hdr(Some(150.0));
                let new = hdr(Some(203.0));
                assert_ne!(old, new);
                assert_eq!(old.pq_white, Some(150.0f32.to_bits()));
                assert_eq!(new.pq_white, Some(203.0f32.to_bits()));
                assert_eq!(hdr(None).pq_white, None);
                for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
                    assert_eq!(output(format, Some(203.0)).pq_white, None);
                }
            }
        }

        #[test]
        fn delayed_corner_upload_uses_the_captured_white() {
            let picture = Picture { width: 1, height: 1, pixels: vec![[255, 255, 255, 255]] };
            let snapshot = |white| Output::with_hdr_white(Place::Corner, 1920, 1080, DXGI_FORMAT_R10G10B10A2_UNORM, white);
            let old = snapshot(Some(150.0));
            let new = snapshot(Some(203.0));
            let pixel = |output: Output| {
                let mut word = 0u32;
                // SAFETY: the single pixel occupies the entire four-byte destination.
                unsafe { encode_with_white(&picture, Texel::Rgb10a2, std::ptr::from_mut(&mut word).cast(), 4, output.pq_white) };
                word
            };
            assert_eq!(pixel(new), crate::hdr::pq_word([255; 3], 203.0));
            assert_eq!(pixel(old), crate::hdr::pq_word([255; 3], 150.0));
            assert_eq!(pixel(snapshot(None)), u32::MAX);
        }

        #[test]
        fn large_panels_fit_both_axes_down_to_the_glyph_floor() {
            let row = Row { spans: vec![Span { column: 0, text: "x".repeat(30), tone: Tone::Text }], band: Band::Plain };
            let panel = Panel { columns: 30, rows: vec![row; 40] };
            let fit = |width, height, dpi, panel_percent| {
                let output = Output {
                    width,
                    height,
                    format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    panel_percent,
                    panel_opacity: Some(DEFAULT_PANEL_OPACITY),
                    pq_white: None,
                };
                fit_corner(&panel, output, dpi, height)
            };
            for scale in [0.5, 0.5625, 0.75, 0.9375, 1.125, 1.5] {
                let look = Look::corner(scale);
                let (w, h) = size(&panel, &look);
                let width = look.px(w + 2 * CORNER_INSET);
                let height = look.px(h + 2 * CORNER_INSET);
                assert_eq!(fit(width, 2160, 96, Some(200)), Some(look));
                assert_eq!(fit(3840, height, 96, Some(200)), Some(look));
            }
            // Even 75% at 200% desktop DPI would exceed a 720p output.
            for percent in [75, 100, 200] {
                let look = fit(1280, 720, 192, Some(percent)).unwrap();
                let picture = raster(&panel, look);
                assert_eq!(look.scale, 0.75);
                assert!(picture.width + 2 * look.px(CORNER_INSET) <= 1280);
                assert!(picture.height + 2 * look.px(CORNER_INSET) <= 720);
            }
            assert!(fit(1280, 720, 192, None).is_none());
            assert!(fit(640, 360, 96, Some(200)).is_none());
        }
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn small_f9_glyphs_keep_the_last_partial_column() {
        let look = Look::corner(0.5625); // 75% at 96 DPI.
        let mut panel = Panel { columns: 5, rows: vec![Row { band: Band::Plain, spans: vec![] }] };
        let blank = raster(&panel, look);
        panel.rows[0].spans.push(Span { column: 2, text: "H".into(), tone: Tone::Text });
        let image = raster(&panel, look);
        let x = look.px(look.margin + 2 * CELL_W + 1) + 5;
        assert!((0..image.height).any(|y| {
            let i = (y * image.width + x) as usize;
            image.pixels[i] != blank.pixels[i]
        }));
    }

    #[test]
    fn slider_hit_testing_follows_the_rendered_grid() {
        let panel = Panel {
            columns: 76,
            rows: vec![
                Row { band: Band::Title, spans: vec![] },
                Row { band: Band::Rule, spans: vec![] },
                Row {
                    band: Band::Slider { selected: true, start: 34, end: 57, mark: u16::MAX },
                    spans: vec![],
                },
            ],
        };
        for (width, height) in [(1280, 720), (1920, 1080), (3840, 2160), (3440, 1440)] {
            let output = (width, height);
            let s = scale(&panel, width, height);
            let image = raster(&panel, Look::menu(s));
            let x = (MARGIN + 57 * CELL_W) * s;
            let y = (1 + TITLE_H + RULE_H + ROW_H / 2) * s;
            let fg = palette().fg;
            assert_eq!(image.pixels[(y * image.width + x) as usize], [fg[0], fg[1], fg[2], 255]);
            let u = ((width - image.width) / 2 + x) as f32 / width as f32;
            let v = ((height - image.height) / 2 + y) as f32 / height as f32;
            let column = slider_column(&panel, output, [u, v], false).unwrap();
            assert!((column - 57.0).abs() < 0.001);
            assert_eq!(slider_column(&panel, output, [u, 0.0], false), None);
            assert_eq!(slider_column(&panel, output, [u, 0.0], true), Some(column));
        }
        assert_eq!(slider_column(&panel, (800, 600), [0.5; 2], true), None);
    }

    #[test]
    fn overlay_palette_parses_presets_and_token_overrides() {
        assert_eq!(OverlayPalette::parse("ember"), OverlayPalette::EMBER);
        assert_eq!(OverlayPalette::parse("paper"), OverlayPalette::PAPER);
        assert_eq!(OverlayPalette::parse("ink"), OverlayPalette::INK);
        assert_eq!(OverlayPalette::parse("unknown"), OverlayPalette::EMBER);

        let custom = OverlayPalette::parse("obsidian;accent=#ff5500;bg=#101010;ok=#00ff88");
        assert_eq!(custom.bg, [0x10, 0x10, 0x10]);
        assert_eq!(custom.accent, [0xff, 0x55, 0x00]);
        assert_eq!(custom.ok, [0x00, 0xff, 0x88]);
        assert_eq!(custom.fg, OverlayPalette::OBSIDIAN.fg);
    }

    #[test]
    fn overlay_palette_ignores_malformed_hex_values() {
        // Six bytes but not six hex digits: multi-byte text must not panic on a
        // char boundary, and signed pairs must not be read as colour channels.
        let spec = "accent=a\u{e9}\u{e9}b;bg=+f+f+f;fg=-1-1-1;ok=#00ff88";
        let p = OverlayPalette::parse(spec);
        assert_eq!(p.accent, OverlayPalette::EMBER.accent);
        assert_eq!(p.bg, OverlayPalette::EMBER.bg);
        assert_eq!(p.fg, OverlayPalette::EMBER.fg);
        assert_eq!(p.ok, [0x00, 0xff, 0x88]);
    }

    #[test]
    fn location_mode_parses_and_caches_without_bumping_when_unchanged() {
        assert_eq!(LocationMode::parse("off"), Some(LocationMode::Off));
        assert_eq!(LocationMode::parse(" district "), Some(LocationMode::District));
        assert_eq!(LocationMode::parse("COORDS"), Some(LocationMode::Coords));
        assert_eq!(LocationMode::parse("bogus"), None);

        set_live_location("Vice Beach", Some([412.2, -890.4, 15.0]));
        let g1 = live_location_gen();
        assert_eq!(
            live_location_text(LocationMode::District).as_deref(),
            Some("Vice Beach")
        );
        assert_eq!(
            live_location_text(LocationMode::Coords).as_deref(),
            Some("Vice Beach 412,-890")
        );
        // Sub-meter jitter that rounds to the same integer coords must not bump generation.
        set_live_location("Vice Beach", Some([412.4, -889.6, 15.2]));
        assert_eq!(live_location_gen(), g1);
        // Moving across a meter boundary updates cleanly.
        set_live_location("Vice Beach", Some([413.1, -890.0, 15.0]));
        assert!(live_location_gen() > g1);
        assert_eq!(
            live_location_text(LocationMode::Coords).as_deref(),
            Some("Vice Beach 413,-890")
        );
        set_live_location("", None);
        assert_eq!(live_location_text(LocationMode::District), None);
        assert_eq!(live_location_text(LocationMode::Coords), None);
    }

    #[test]
    fn clean_hud_respects_gameplay_pause_gate_and_timed_toast_expires() {
        set_clean_hud(false);
        set_clean_hud_gameplay_active(true);
        assert!(!clean_hud_suppressing());

        assert!(toggle_clean_hud());
        assert!(clean_hud_suppressing());
        // Opening pause menu / map / main menu must immediately reveal title UI.
        set_clean_hud_gameplay_active(false);
        assert!(!clean_hud_suppressing());
        set_clean_hud_gameplay_active(true);
        assert!(clean_hud_suppressing());
        assert!(!toggle_clean_hud());
        assert!(!clean_hud_suppressing());

        // Timed toast shows and auto-hides past its deadline.
        show_clean_hud_toast(true, "F11");
        assert!(SLOTS[Place::Toast as usize].shown.load(Ordering::Acquire));
        expire_timed_toast_at(Instant::now() + Duration::from_secs(2));
        assert!(!SLOTS[Place::Toast as usize].shown.load(Ordering::Acquire));
    }
}
