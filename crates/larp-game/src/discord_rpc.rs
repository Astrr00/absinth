//! Discord Rich Presence protocol, formatting, and throttling for Absinth.
//!
//! Pure-Rust, zero-dependency implementation of:
//! - Environment configuration (`LARP_DISCORD_RPC`, `LARP_DISCORD_APP_ID`,
//!   `LARP_GAME_LANGUAGE` / `LARP_GAME_LANG`) with built-in default Application ID
//! - Title presence snapshot model and EN/DE activity formatter enforcing
//!   Discord's `2..=128` character field limits
//! - Deduplication and trailing-edge rate-limiting (`5s` minimum interval)
//! - Discord IPC v1 binary framing (`Handshake`, `Frame`, `Close`, `Ping`, `Pong`),
//!   RFC 8259 JSON encoding, and minimal reply parsing (`READY`, `ERROR`, `CLOSE`)

use std::fmt::{self, Write as _};
use std::time::{Duration, Instant};

/// Official built-in Discord Application ID for Absinth.
pub const DEFAULT_DISCORD_APP_ID: &str = "1576319461319774308";

/// Sanity cap on incoming and outgoing IPC frame payloads (256 KiB).
pub const MAX_FRAME_LEN: usize = 256 * 1024;

/// Discord Rich Presence field bounds (in Unicode scalar values).
pub const MIN_FIELD_CHARS: usize = 2;
pub const MAX_FIELD_CHARS: usize = 128;

/// Minimum interval between consecutive `SET_ACTIVITY` updates to avoid rate limits.
pub const DEFAULT_MIN_UPDATE_INTERVAL: Duration = Duration::from_secs(5);

/// Maximum wanted level supported by the title (`0..=6`).
pub const MAX_WANTED_LEVEL: u8 = 6;

/// Parses `LARP_DISCORD_RPC` (enabled by default; disabled by `0`/`off`/`false`/`no`).
pub fn parse_enabled_value(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "off" | "false" | "no")
    )
}

/// Returns whether Discord Rich Presence is enabled via `LARP_DISCORD_RPC` (default on).
pub fn rpc_enabled() -> bool {
    parse_enabled_value(std::env::var("LARP_DISCORD_RPC").ok().as_deref())
}

/// Validates a Discord Application ID snowflake (17 to 20 ASCII digits).
pub fn validate_app_id(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if (17..=20).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Some(trimmed)
    } else {
        None
    }
}

/// Resolves the Discord Application ID from an optional override string.
/// Returns `(app_id, fell_back_due_to_invalid_override)`.
pub fn resolve_app_id_from(raw: Option<&str>) -> (String, bool) {
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (DEFAULT_DISCORD_APP_ID.to_owned(), false);
    };
    if let Some(valid) = validate_app_id(value) {
        (valid.to_owned(), false)
    } else {
        (DEFAULT_DISCORD_APP_ID.to_owned(), true)
    }
}

/// Resolves the Discord Application ID from `LARP_DISCORD_APP_ID` or [`DEFAULT_DISCORD_APP_ID`].
pub fn resolve_app_id() -> (String, bool) {
    resolve_app_id_from(std::env::var("LARP_DISCORD_APP_ID").ok().as_deref())
}

/// Display language for formatted Discord Rich Presence strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresenceLocale {
    #[default]
    En,
    De,
}

fn is_locale_passthrough(s: &str) -> bool {
    s.is_empty()
        || s.eq_ignore_ascii_case("auto")
        || s.eq_ignore_ascii_case("default")
        || s.eq_ignore_ascii_case("system")
}

fn is_german_locale(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    lower == "de" || lower.starts_with("de-") || lower.starts_with("de_")
}

/// Resolves presence locale from `LARP_GAME_LANGUAGE` (preferred) then `LARP_GAME_LANG`.
pub fn resolve_locale_from(game_language: Option<&str>, game_lang: Option<&str>) -> PresenceLocale {
    let tag = game_language
        .map(str::trim)
        .filter(|s| !is_locale_passthrough(s))
        .or_else(|| game_lang.map(str::trim).filter(|s| !is_locale_passthrough(s)));
    if tag.is_some_and(is_german_locale) {
        PresenceLocale::De
    } else {
        PresenceLocale::En
    }
}

/// Detects presence locale from the process environment.
pub fn detect_locale() -> PresenceLocale {
    let game_language = std::env::var("LARP_GAME_LANGUAGE").ok();
    let game_lang = std::env::var("LARP_GAME_LANG").ok();
    resolve_locale_from(game_language.as_deref(), game_lang.as_deref())
}

/// High-level gameplay phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GameMode {
    #[default]
    Starting,
    MainMenu,
    Loading,
    Paused,
    InWorld,
}

/// Active playable protagonist(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Character {
    Jason,
    Lucia,
    JasonAndLucia,
}

impl Character {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Jason => "Jason",
            Self::Lucia => "Lucia",
            Self::JasonAndLucia => "Jason & Lucia",
        }
    }
}

/// Built-in Rich Presence activity category (`PRESENCE_ACTIVITY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    Racing,
    Shopping,
    Idle,
}

impl ActivityKind {
    pub const fn label(self, locale: PresenceLocale) -> &'static str {
        match (self, locale) {
            (Self::Racing, PresenceLocale::En) => "Racing",
            (Self::Shopping, PresenceLocale::En) => "Shopping",
            (Self::Idle, PresenceLocale::En) => "Idle",
            (Self::Racing, PresenceLocale::De) => "Rennen",
            (Self::Shopping, PresenceLocale::De) => "Beim Einkaufen",
            (Self::Idle, PresenceLocale::De) => "Untätig",
        }
    }
}

/// Current player locomotion / activity mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TravelMode {
    OnFoot,
    Driving,
    Flying,
    Boating,
    Swimming,
}

impl TravelMode {
    pub const fn label(self, locale: PresenceLocale) -> &'static str {
        match (self, locale) {
            (Self::OnFoot, PresenceLocale::En) => "On foot",
            (Self::Driving, PresenceLocale::En) => "Driving",
            (Self::Flying, PresenceLocale::En) => "Flying",
            (Self::Boating, PresenceLocale::En) => "Boating",
            (Self::Swimming, PresenceLocale::En) => "Swimming",
            (Self::OnFoot, PresenceLocale::De) => "Zu Fuß",
            (Self::Driving, PresenceLocale::De) => "Im Fahrzeug",
            (Self::Flying, PresenceLocale::De) => "In der Luft",
            (Self::Boating, PresenceLocale::De) => "Auf dem Wasser",
            (Self::Swimming, PresenceLocale::De) => "Am Schwimmen",
        }
    }
}

/// Live gameplay state snapshot reported by runtime hooks/readers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PresenceSnapshot {
    pub mode: GameMode,
    /// Specific neighborhood / district (e.g. `"Ocean Beach"`).
    pub district: Option<String>,
    /// Broader region / city / county (e.g. `"Vice City"`, `"Leonida Keys"`).
    pub region: Option<String>,
    /// Active mission title, when known (e.g. `"Gone Fishing"`).
    pub mission: Option<String>,
    /// Current story chapter (`1..=5`), from built-in Rich Presence (`PR_CHAPTER1..5`).
    pub chapter: Option<u8>,
    /// True while a story/side mission script holds `ON_MISSION_FLAG`.
    pub on_mission: bool,
    /// True while a freeroam random event holds `RANDOM_EVENT_FLAG`.
    pub random_event: bool,
    /// Built-in Rich Presence activity (`PRESENCE_ACTIVITY`).
    pub activity: Option<ActivityKind>,
    /// Active playable character(s).
    pub character: Option<Character>,
    /// Wanted level clamped to `0..=6`.
    pub wanted_level: u8,
    /// Current locomotion mode.
    pub travel: Option<TravelMode>,
    /// Native presence text fallback if supplied directly by the title.
    pub raw_presence: Option<String>,
}

/// Formatted Discord Rich Presence activity fields ready for `SET_ACTIVITY`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityPayload {
    pub details: Option<String>,
    pub state: Option<String>,
    pub start_timestamp: Option<u64>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
}

/// Normalizes whitespace/control characters and enforces Discord's `2..=128` char bounds.
pub fn clamp_discord_field(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let ch = if ch.is_control() || ch.is_whitespace() { ' ' } else { ch };
        if ch == ' ' {
            if !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    if cleaned.ends_with(' ') {
        cleaned.pop();
    }
    let count = cleaned.chars().count();
    if count < MIN_FIELD_CHARS {
        return None;
    }
    if count <= MAX_FIELD_CHARS {
        return Some(cleaned);
    }
    let mut truncated: String = cleaned.chars().take(MAX_FIELD_CHARS - 1).collect();
    while truncated.ends_with(' ') && truncated.chars().count() > MIN_FIELD_CHARS - 1 {
        truncated.pop();
    }
    truncated.push('…');
    Some(truncated)
}

fn clean_opt(text: Option<&str>) -> Option<String> {
    text.and_then(|s| {
        let mut out = String::with_capacity(s.len());
        let mut prev_space = true;
        for ch in s.chars() {
            let ch = if ch.is_control() || ch.is_whitespace() { ' ' } else { ch };
            if ch == ' ' {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            } else {
                out.push(ch);
                prev_space = false;
            }
        }
        if out.ends_with(' ') {
            out.pop();
        }
        (!out.is_empty()).then_some(out)
    })
}

fn format_location(district: Option<&str>, region: Option<&str>) -> Option<String> {
    match (clean_opt(district), clean_opt(region)) {
        (Some(d), Some(r)) if d.eq_ignore_ascii_case(&r) => Some(d),
        (Some(d), Some(r)) => Some(format!("{d}, {r}")),
        (Some(d), None) => Some(d),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn format_wanted(wanted_level: u8, travel: Option<TravelMode>, locale: PresenceLocale) -> String {
    let stars = "★".repeat(usize::from(wanted_level.min(MAX_WANTED_LEVEL)));
    let prefix = match locale {
        PresenceLocale::En => "Wanted",
        PresenceLocale::De => "Gesucht",
    };
    match travel {
        Some(t) => format!("{prefix} {stars} · {}", t.label(locale)),
        None => format!("{prefix} {stars}"),
    }
}

fn format_chapter(chapter: u8, locale: PresenceLocale) -> String {
    match locale {
        PresenceLocale::En => format!("Chapter {chapter}"),
        PresenceLocale::De => format!("Kapitel {chapter}"),
    }
}

fn format_story_mission(chapter: Option<u8>, locale: PresenceLocale) -> String {
    let base = match locale {
        PresenceLocale::En => "Story Mission",
        PresenceLocale::De => "Story-Mission",
    };
    match chapter {
        Some(ch) => format!("{base} · {}", format_chapter(ch, locale)),
        None => base.to_owned(),
    }
}

fn format_playing_as(character: Character, locale: PresenceLocale) -> String {
    match locale {
        PresenceLocale::En => format!("Playing as {}", character.display_name()),
        PresenceLocale::De => format!("Spielt als {}", character.display_name()),
    }
}

/// Formats a [`PresenceSnapshot`] into an [`ActivityPayload`] with fixed session `start_timestamp`.
pub fn format_activity(
    snapshot: &PresenceSnapshot,
    start_timestamp: u64,
    locale: PresenceLocale,
) -> ActivityPayload {
    let location = format_location(snapshot.district.as_deref(), snapshot.region.as_deref());
    let mission = clean_opt(snapshot.mission.as_deref());
    let raw = clean_opt(snapshot.raw_presence.as_deref());
    let chapter = snapshot.chapter.filter(|&c| (1..=5).contains(&c));
    let wanted = snapshot.wanted_level.min(MAX_WANTED_LEVEL);
    let active_activity = snapshot.activity.filter(|&a| a != ActivityKind::Idle);

    let (details_raw, state_raw) = match snapshot.mode {
        GameMode::Starting => (
            match locale {
                PresenceLocale::En => "Starting up".to_owned(),
                PresenceLocale::De => "Wird gestartet".to_owned(),
            },
            raw,
        ),
        GameMode::MainMenu => (
            match locale {
                PresenceLocale::En => "Main Menu".to_owned(),
                PresenceLocale::De => "Hauptmenü".to_owned(),
            },
            raw,
        ),
        GameMode::Loading => (
            match locale {
                PresenceLocale::En => "Loading Leonida".to_owned(),
                PresenceLocale::De => "Lädt Leonida".to_owned(),
            },
            location.or_else(|| chapter.map(|c| format_chapter(c, locale))).or(raw),
        ),
        GameMode::Paused => {
            let state = mission
                .map(|m| format!("Mission: {m}"))
                .or_else(|| snapshot.on_mission.then(|| format_story_mission(chapter, locale)))
                .or(location)
                .or_else(|| chapter.map(|c| format_chapter(c, locale)))
                .or(raw);
            (
                match locale {
                    PresenceLocale::En => "Paused".to_owned(),
                    PresenceLocale::De => "Pausiert".to_owned(),
                },
                state,
            )
        }
        GameMode::InWorld => {
            let mut char_in_details = false;
            let details = if let Some(ref m) = mission {
                format!("Mission: {m}")
            } else if snapshot.on_mission {
                format_story_mission(chapter, locale)
            } else if wanted > 0 {
                format_wanted(wanted, snapshot.travel, locale)
            } else if let Some(act) = active_activity {
                if let Some(c) = snapshot.character {
                    char_in_details = true;
                    format!("{} · {}", act.label(locale), c.display_name())
                } else {
                    act.label(locale).to_owned()
                }
            } else if snapshot.random_event {
                let ev = match locale {
                    PresenceLocale::En => "Freeroam Event",
                    PresenceLocale::De => "Zufallsereignis",
                };
                if let Some(c) = snapshot.character {
                    char_in_details = true;
                    format!("{ev} · {}", c.display_name())
                } else {
                    ev.to_owned()
                }
            } else if let (Some(c), Some(t)) = (snapshot.character, snapshot.travel) {
                char_in_details = true;
                format!("{} · {}", c.display_name(), t.label(locale))
            } else if let Some(c) = snapshot.character {
                char_in_details = true;
                format_playing_as(c, locale)
            } else if let Some(t) = snapshot.travel {
                t.label(locale).to_owned()
            } else if let Some(ref r) = raw {
                r.clone()
            } else {
                match locale {
                    PresenceLocale::En => "Exploring Leonida".to_owned(),
                    PresenceLocale::De => "Erkundet Leonida".to_owned(),
                }
            };

            let state = if let Some(loc) = location {
                if !char_in_details
                    && let Some(c) = snapshot.character
                {
                    Some(format!("{loc} · {}", c.display_name()))
                } else {
                    Some(loc)
                }
            } else if !char_in_details && (mission.is_some() || snapshot.on_mission || wanted > 0) {
                if let Some(c) = snapshot.character {
                    Some(format_playing_as(c, locale))
                } else if let Some(ch) = chapter.filter(|_| mission.is_some()) {
                    Some(format_chapter(ch, locale))
                } else {
                    raw.filter(|r| r != &details).or_else(|| Some("Leonida".to_owned()))
                }
            } else if let Some(ch) = chapter.filter(|_| !snapshot.on_mission) {
                Some(format_chapter(ch, locale))
            } else if let Some(r) = raw.filter(|r| r != &details) {
                Some(r)
            } else if details.contains("Leonida") {
                Some(match locale {
                    PresenceLocale::En => "Freeroam".to_owned(),
                    PresenceLocale::De => "Freies Spiel".to_owned(),
                })
            } else {
                Some("Leonida".to_owned())
            };

            (details, state)
        }
    };

    ActivityPayload {
        details: clamp_discord_field(&details_raw),
        state: state_raw.as_deref().and_then(clamp_discord_field),
        start_timestamp: Some(start_timestamp),
        large_image: None,
        large_text: None,
        small_image: None,
        small_text: None,
    }
}

/// Deduplicates identical presence payloads and enforces a trailing-edge minimum update interval.
#[derive(Debug, Clone)]
pub struct PresenceThrottle {
    min_interval: Duration,
    desired: Option<ActivityPayload>,
    last_sent: Option<ActivityPayload>,
    last_sent_at: Option<Instant>,
}

impl PresenceThrottle {
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            desired: None,
            last_sent: None,
            last_sent_at: None,
        }
    }

    /// Updates the desired activity (coalescing any pending un-sent activity).
    pub fn set_desired(&mut self, activity: ActivityPayload) {
        self.desired = Some(activity);
    }

    /// Returns the next activity to send if it differs from the last sent payload and the
    /// rate-limit interval has elapsed.
    pub fn poll_due(&mut self, now: Instant) -> Option<ActivityPayload> {
        let desired = self.desired.as_ref()?;
        if self.last_sent.as_ref() == Some(desired) {
            return None;
        }
        let allowed = self
            .last_sent_at
            .is_none_or(|at| now.saturating_duration_since(at) >= self.min_interval);
        if !allowed {
            return None;
        }
        let act = desired.clone();
        self.last_sent = Some(act.clone());
        self.last_sent_at = Some(now);
        Some(act)
    }

    /// Returns the time remaining until a pending different activity becomes due, or `None` if
    /// nothing is pending.
    pub fn time_until_due(&self, now: Instant) -> Option<Duration> {
        let desired = self.desired.as_ref()?;
        if self.last_sent.as_ref() == Some(desired) {
            return None;
        }
        let elapsed = self
            .last_sent_at
            .map_or(self.min_interval, |at| now.saturating_duration_since(at));
        Some(self.min_interval.saturating_sub(elapsed))
    }

    /// Resets sent tracking on disconnect while keeping the latest desired activity for immediate
    /// re-publication upon reconnect.
    pub fn on_disconnected(&mut self) {
        self.last_sent = None;
        self.last_sent_at = None;
    }
}

/// Discord IPC v1 binary frame opcodes.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    Handshake = 0,
    Frame = 1,
    Close = 2,
    Ping = 3,
    Pong = 4,
}

impl Opcode {
    pub const fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Handshake),
            1 => Some(Self::Frame),
            2 => Some(Self::Close),
            3 => Some(Self::Ping),
            4 => Some(Self::Pong),
            _ => None,
        }
    }
}

/// Framing error returned when encoding or decoding a Discord IPC v1 packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    InvalidOpcode(u32),
    PayloadTooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOpcode(op) => write!(f, "invalid Discord IPC opcode {op}"),
            Self::PayloadTooLarge(len) => {
                write!(f, "Discord IPC payload length {len} exceeds cap {MAX_FRAME_LEN}")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// Encodes a Discord IPC v1 binary frame: `[op: u32 LE][len: u32 LE][payload]`.
pub fn encode_frame(op: Opcode, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(FrameError::PayloadTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&(op as u32).to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decodes and validates an 8-byte Discord IPC v1 frame header.
pub fn decode_frame_header(header: [u8; 8]) -> Result<(Opcode, usize), FrameError> {
    let raw_op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let raw_len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    let op = Opcode::from_u32(raw_op).ok_or(FrameError::InvalidOpcode(raw_op))?;
    if raw_len > MAX_FRAME_LEN {
        return Err(FrameError::PayloadTooLarge(raw_len));
    }
    Ok((op, raw_len))
}

/// Escapes `s` as the inner contents of an RFC 8259 JSON string literal (preserving UTF-8).
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0C' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    out.push_str(&json_escape(s));
    out.push('"');
}

/// Encodes the initial Discord IPC v1 handshake payload (`op = 0`).
pub fn encode_handshake(client_id: &str) -> String {
    let mut out = String::with_capacity(32 + client_id.len());
    out.push_str("{\"v\":1,\"client_id\":");
    push_json_str(&mut out, client_id);
    out.push('}');
    out
}

/// Encodes a `SET_ACTIVITY` command payload (`op = 1`).
/// Passing `activity = None` encodes `"activity":null` to clear Rich Presence cleanly.
pub fn encode_set_activity(pid: u32, activity: Option<&ActivityPayload>, nonce: &str) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("{\"cmd\":\"SET_ACTIVITY\",\"args\":{\"pid\":");
    let _ = write!(out, "{pid}");
    out.push_str(",\"activity\":");
    match activity {
        None => out.push_str("null"),
        Some(act) => {
            out.push('{');
            let mut first = true;
            let mut sep = |buf: &mut String| {
                if !first {
                    buf.push(',');
                }
                first = false;
            };
            if let Some(ref details) = act.details {
                sep(&mut out);
                out.push_str("\"details\":");
                push_json_str(&mut out, details);
            }
            if let Some(ref state) = act.state {
                sep(&mut out);
                out.push_str("\"state\":");
                push_json_str(&mut out, state);
            }
            if let Some(start) = act.start_timestamp {
                sep(&mut out);
                let _ = write!(out, "\"timestamps\":{{\"start\":{start}}}");
            }
            let has_assets = act.large_image.is_some()
                || act.large_text.is_some()
                || act.small_image.is_some()
                || act.small_text.is_some();
            if has_assets {
                sep(&mut out);
                out.push_str("\"assets\":{");
                let mut a_first = true;
                for (key, value) in [
                    ("large_image", act.large_image.as_deref()),
                    ("large_text", act.large_text.as_deref()),
                    ("small_image", act.small_image.as_deref()),
                    ("small_text", act.small_text.as_deref()),
                ] {
                    if let Some(val) = value {
                        if !a_first {
                            out.push(',');
                        }
                        a_first = false;
                        out.push('"');
                        out.push_str(key);
                        out.push_str("\":");
                        push_json_str(&mut out, val);
                    }
                }
                out.push('}');
            }
            out.push('}');
        }
    }
    out.push_str("},\"nonce\":");
    push_json_str(&mut out, nonce);
    out.push('}');
    out
}

/// Decoded Discord IPC server reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcReply {
    Ready,
    ActivityAck,
    Error {
        code: Option<i64>,
        message: Option<String>,
    },
    Close {
        code: Option<i64>,
        message: Option<String>,
    },
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Other,
}

/// Parses a Discord IPC frame received from the server without external JSON crates.
pub fn parse_ipc_reply(op: Opcode, payload: &[u8]) -> IpcReply {
    match op {
        Opcode::Ping => return IpcReply::Ping(payload.to_vec()),
        Opcode::Pong => return IpcReply::Pong(payload.to_vec()),
        Opcode::Handshake => return IpcReply::Other,
        Opcode::Close | Opcode::Frame => {}
    }

    let fields = std::str::from_utf8(payload)
        .ok()
        .and_then(parse_reply_fields)
        .unwrap_or_default();

    if op == Opcode::Close {
        return IpcReply::Close {
            code: fields.code.or(fields.data_code),
            message: fields.message.or(fields.data_message),
        };
    }

    if fields.cmd.as_deref() == Some("DISPATCH") && fields.evt.as_deref() == Some("READY") {
        return IpcReply::Ready;
    }
    if fields.evt.as_deref() == Some("ERROR") {
        return IpcReply::Error {
            code: fields.data_code.or(fields.code),
            message: fields.data_message.or(fields.message),
        };
    }
    if fields.cmd.as_deref() == Some("SET_ACTIVITY") {
        return IpcReply::ActivityAck;
    }
    IpcReply::Other
}

#[derive(Default)]
struct ReplyFields {
    cmd: Option<String>,
    evt: Option<String>,
    code: Option<i64>,
    message: Option<String>,
    data_code: Option<i64>,
    data_message: Option<String>,
}

fn parse_reply_fields(text: &str) -> Option<ReplyFields> {
    let bytes = text.as_bytes();
    let mut pos = 0;
    let mut out = ReplyFields::default();
    skip_ws(bytes, &mut pos);
    if !consume_byte(bytes, &mut pos, b'{') {
        return None;
    }
    loop {
        skip_ws(bytes, &mut pos);
        if consume_byte(bytes, &mut pos, b'}') {
            break;
        }
        let key = parse_json_string(bytes, &mut pos)?;
        skip_ws(bytes, &mut pos);
        if !consume_byte(bytes, &mut pos, b':') {
            return None;
        }
        skip_ws(bytes, &mut pos);
        match key.as_str() {
            "cmd" => out.cmd = parse_opt_string(bytes, &mut pos)?,
            "evt" => out.evt = parse_opt_string(bytes, &mut pos)?,
            "code" => out.code = parse_opt_i64(bytes, &mut pos)?,
            "message" => out.message = parse_opt_string(bytes, &mut pos)?,
            "data" => parse_data_object(bytes, &mut pos, &mut out)?,
            _ => skip_json_value(bytes, &mut pos, 0)?,
        }
        skip_ws(bytes, &mut pos);
        if consume_byte(bytes, &mut pos, b',') {
            continue;
        }
        if consume_byte(bytes, &mut pos, b'}') {
            break;
        }
        return None;
    }
    Some(out)
}

fn parse_data_object(bytes: &[u8], pos: &mut usize, out: &mut ReplyFields) -> Option<()> {
    skip_ws(bytes, pos);
    if bytes.get(*pos) != Some(&b'{') {
        return skip_json_value(bytes, pos, 0);
    }
    *pos += 1;
    loop {
        skip_ws(bytes, pos);
        if consume_byte(bytes, pos, b'}') {
            return Some(());
        }
        let key = parse_json_string(bytes, pos)?;
        skip_ws(bytes, pos);
        if !consume_byte(bytes, pos, b':') {
            return None;
        }
        skip_ws(bytes, pos);
        match key.as_str() {
            "code" => out.data_code = parse_opt_i64(bytes, pos)?,
            "message" => out.data_message = parse_opt_string(bytes, pos)?,
            _ => skip_json_value(bytes, pos, 0)?,
        }
        skip_ws(bytes, pos);
        if consume_byte(bytes, pos, b',') {
            continue;
        }
        if consume_byte(bytes, pos, b'}') {
            return Some(());
        }
        return None;
    }
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while let Some(&b) = bytes.get(*pos) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else {
            break;
        }
    }
}

fn consume_byte(bytes: &[u8], pos: &mut usize, expected: u8) -> bool {
    if bytes.get(*pos) == Some(&expected) {
        *pos += 1;
        true
    } else {
        false
    }
}

fn parse_opt_string(bytes: &[u8], pos: &mut usize) -> Option<Option<String>> {
    skip_ws(bytes, pos);
    if bytes.get(*pos) == Some(&b'"') {
        Some(Some(parse_json_string(bytes, pos)?))
    } else {
        skip_json_value(bytes, pos, 0)?;
        Some(None)
    }
}

fn parse_opt_i64(bytes: &[u8], pos: &mut usize) -> Option<Option<i64>> {
    skip_ws(bytes, pos);
    let start = *pos;
    if bytes.get(*pos) == Some(&b'-') {
        *pos += 1;
    }
    let digits_start = *pos;
    while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
        *pos += 1;
    }
    if *pos > digits_start && !matches!(bytes.get(*pos), Some(b'.' | b'e' | b'E')) {
        let s = std::str::from_utf8(&bytes[start..*pos]).ok()?;
        return Some(s.parse::<i64>().ok());
    }
    *pos = start;
    skip_json_value(bytes, pos, 0)?;
    Some(None)
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = bytes.get(*pos..*pos + 4)?;
    let s = std::str::from_utf8(slice).ok()?;
    let val = u16::from_str_radix(s, 16).ok()?;
    *pos += 4;
    Some(val)
}

fn parse_json_string(bytes: &[u8], pos: &mut usize) -> Option<String> {
    if !consume_byte(bytes, pos, b'"') {
        return None;
    }
    let mut out = String::new();
    while let Some(&b) = bytes.get(*pos) {
        if b == b'"' {
            *pos += 1;
            return Some(out);
        }
        if b == b'\\' {
            *pos += 1;
            let esc = *bytes.get(*pos)?;
            *pos += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\x08'),
                b'f' => out.push('\x0C'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' => {
                    let code = parse_hex4(bytes, pos)?;
                    if (0xD800..=0xDBFF).contains(&code)
                        && bytes.get(*pos..*pos + 2) == Some(b"\\u")
                    {
                        *pos += 2;
                        let low = parse_hex4(bytes, pos)?;
                        if (0xDC00..=0xDFFF).contains(&low) {
                            let combined = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            if let Some(c) = char::from_u32(combined) {
                                out.push(c);
                            }
                        }
                    } else if let Some(c) = char::from_u32(u32::from(code)) {
                        out.push(c);
                    }
                }
                _ => return None,
            }
            continue;
        }
        if b < 0x20 {
            return None;
        }
        if b < 0x80 {
            out.push(b as char);
            *pos += 1;
            continue;
        }
        let width = match b {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return None,
        };
        let slice = bytes.get(*pos..*pos + width)?;
        let ch = std::str::from_utf8(slice).ok()?.chars().next()?;
        out.push(ch);
        *pos += width;
    }
    None
}

fn skip_json_value(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<()> {
    if depth > 32 {
        return None;
    }
    skip_ws(bytes, pos);
    let &b = bytes.get(*pos)?;
    match b {
        b'"' => {
            let _ = parse_json_string(bytes, pos)?;
            Some(())
        }
        b'{' => {
            *pos += 1;
            loop {
                skip_ws(bytes, pos);
                if consume_byte(bytes, pos, b'}') {
                    return Some(());
                }
                let _ = parse_json_string(bytes, pos)?;
                skip_ws(bytes, pos);
                if !consume_byte(bytes, pos, b':') {
                    return None;
                }
                skip_json_value(bytes, pos, depth + 1)?;
                skip_ws(bytes, pos);
                if consume_byte(bytes, pos, b',') {
                    continue;
                }
                return consume_byte(bytes, pos, b'}').then_some(());
            }
        }
        b'[' => {
            *pos += 1;
            loop {
                skip_ws(bytes, pos);
                if consume_byte(bytes, pos, b']') {
                    return Some(());
                }
                skip_json_value(bytes, pos, depth + 1)?;
                skip_ws(bytes, pos);
                if consume_byte(bytes, pos, b',') {
                    continue;
                }
                return consume_byte(bytes, pos, b']').then_some(());
            }
        }
        b't' => bytes
            .get(*pos..*pos + 4)
            .filter(|s| *s == b"true")
            .map(|_| *pos += 4),
        b'f' => bytes
            .get(*pos..*pos + 5)
            .filter(|s| *s == b"false")
            .map(|_| *pos += 5),
        b'n' => bytes
            .get(*pos..*pos + 4)
            .filter(|s| *s == b"null")
            .map(|_| *pos += 4),
        b'-' | b'0'..=b'9' => {
            if b == b'-' {
                *pos += 1;
            }
            let d = *pos;
            while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                *pos += 1;
            }
            if *pos == d {
                return None;
            }
            if bytes.get(*pos) == Some(&b'.') {
                *pos += 1;
                let f = *pos;
                while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                    *pos += 1;
                }
                if *pos == f {
                    return None;
                }
            }
            if matches!(bytes.get(*pos), Some(b'e' | b'E')) {
                *pos += 1;
                if matches!(bytes.get(*pos), Some(b'+' | b'-')) {
                    *pos += 1;
                }
                let e = *pos;
                while bytes.get(*pos).is_some_and(u8::is_ascii_digit) {
                    *pos += 1;
                }
                if *pos == e {
                    return None;
                }
            }
            Some(())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_switch_and_app_id_resolution_follow_defaults_and_validation() {
        assert!(parse_enabled_value(None));
        assert!(parse_enabled_value(Some("")));
        assert!(parse_enabled_value(Some("1")));
        assert!(parse_enabled_value(Some("on")));
        assert!(parse_enabled_value(Some("true")));
        assert!(!parse_enabled_value(Some("0")));
        assert!(!parse_enabled_value(Some(" 0 ")));
        assert!(!parse_enabled_value(Some("OFF")));
        assert!(!parse_enabled_value(Some("False")));
        assert!(!parse_enabled_value(Some("no")));

        assert_eq!(validate_app_id(DEFAULT_DISCORD_APP_ID), Some(DEFAULT_DISCORD_APP_ID));
        assert_eq!(validate_app_id(" 12345678901234567 "), Some("12345678901234567"));
        assert_eq!(validate_app_id("12345678901234567890"), Some("12345678901234567890"));
        assert_eq!(validate_app_id("1234567890123456"), None);
        assert_eq!(validate_app_id("123456789012345678901"), None);
        assert_eq!(validate_app_id("157631946131977430a"), None);

        assert_eq!(resolve_app_id_from(None), (DEFAULT_DISCORD_APP_ID.into(), false));
        assert_eq!(resolve_app_id_from(Some("  ")), (DEFAULT_DISCORD_APP_ID.into(), false));
        assert_eq!(
            resolve_app_id_from(Some("999999999999999999")),
            ("999999999999999999".into(), false)
        );
        assert_eq!(
            resolve_app_id_from(Some("not-a-snowflake")),
            (DEFAULT_DISCORD_APP_ID.into(), true)
        );
    }

    #[test]
    fn locale_prefers_larp_game_language_then_falls_back_to_larp_game_lang() {
        assert_eq!(resolve_locale_from(Some("de-DE"), Some("en-US")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("de_AT"), Some("en-US")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("DE"), None), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("en-US"), Some("de-DE")), PresenceLocale::En);
        // Pass-through aliases ("auto", "default", "system") never mis-match "de".
        assert_eq!(resolve_locale_from(Some("default"), None), PresenceLocale::En);
        assert_eq!(resolve_locale_from(Some("DEFAULT"), Some("de-DE")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("system"), Some("de-CH")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("auto"), Some("de-DE")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(Some("defoo"), None), PresenceLocale::En);
        assert_eq!(resolve_locale_from(None, Some("default")), PresenceLocale::En);
        assert_eq!(resolve_locale_from(None, Some("de")), PresenceLocale::De);
        assert_eq!(resolve_locale_from(None, None), PresenceLocale::En);
    }

    #[test]
    fn binary_framing_round_trips_all_opcodes_and_rejects_invalid_headers() {
        for op in [Opcode::Handshake, Opcode::Frame, Opcode::Close, Opcode::Ping, Opcode::Pong] {
            let payload = br#"{"ok":true}"#;
            let frame = encode_frame(op, payload).unwrap();
            assert_eq!(frame.len(), 8 + payload.len());
            let (decoded_op, decoded_len) =
                decode_frame_header(frame[..8].try_into().unwrap()).unwrap();
            assert_eq!(decoded_op, op);
            assert_eq!(decoded_len, payload.len());
            assert_eq!(&frame[8..], payload);
        }

        let bad_op = [9, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(decode_frame_header(bad_op), Err(FrameError::InvalidOpcode(9)));

        let too_big = [1, 0, 0, 0, 0, 0, 0x10, 0]; // 1 MiB
        assert_eq!(
            decode_frame_header(too_big),
            Err(FrameError::PayloadTooLarge(0x10_0000))
        );
        let huge = vec![b'x'; MAX_FRAME_LEN + 1];
        assert_eq!(
            encode_frame(Opcode::Frame, &huge),
            Err(FrameError::PayloadTooLarge(MAX_FRAME_LEN + 1))
        );
    }

    #[test]
    fn json_encoding_escapes_control_chars_preserves_utf8_and_handles_null_clear() {
        assert_eq!(
            encode_handshake(DEFAULT_DISCORD_APP_ID),
            r#"{"v":1,"client_id":"1576319461319774308"}"#
        );
        assert_eq!(
            encode_set_activity(4242, None, "4242-9"),
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":4242,"activity":null},"nonce":"4242-9"}"#
        );

        let activity = ActivityPayload {
            details: Some("Mission: \"Gone\\Fishing\"\n\t\x01".into()),
            state: Some("Ocean Beach · Größe ★★★".into()),
            start_timestamp: Some(1_765_500_000),
            large_image: None,
            large_text: None,
            small_image: None,
            small_text: None,
        };
        let encoded = encode_set_activity(1337, Some(&activity), "1337-1");
        assert_eq!(
            encoded,
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":1337,"activity":{"details":"Mission: \"Gone\\Fishing\"\n\t\u0001","state":"Ocean Beach · Größe ★★★","timestamps":{"start":1765500000}}},"nonce":"1337-1"}"#
        );
        assert!(!encoded.contains("\"assets\""));

        let with_assets = ActivityPayload {
            details: Some("Exploring Leonida".into()),
            state: None,
            start_timestamp: Some(10),
            large_image: Some("vice_icon".into()),
            large_text: Some("Grand Theft Auto VI".into()),
            small_image: None,
            small_text: None,
        };
        let encoded_assets = encode_set_activity(7, Some(&with_assets), "7-2");
        assert!(encoded_assets.contains(r#""assets":{"large_image":"vice_icon","large_text":"Grand Theft Auto VI"}"#));
    }

    #[test]
    fn reply_parser_handles_ready_error_close_4000_ping_pong_and_malformed_input() {
        assert_eq!(
            parse_ipc_reply(
                Opcode::Frame,
                br#"{"cmd":"DISPATCH","data":{"v":1,"user":{"username":"dev"}},"evt":"READY","nonce":null}"#
            ),
            IpcReply::Ready
        );
        assert_eq!(
            parse_ipc_reply(
                Opcode::Frame,
                br#"{"cmd":"SET_ACTIVITY","data":{"name":"GTA VI"},"evt":null,"nonce":"1"}"#
            ),
            IpcReply::ActivityAck
        );
        assert_eq!(
            parse_ipc_reply(
                Opcode::Frame,
                br#"{"cmd":"SET_ACTIVITY","data":{"code":4002,"message":"Bad \"payload\""},"evt":"ERROR","nonce":"2"}"#
            ),
            IpcReply::Error {
                code: Some(4002),
                message: Some("Bad \"payload\"".into()),
            }
        );
        assert_eq!(
            parse_ipc_reply(
                Opcode::Close,
                br#"{"code":4000,"message":"Invalid Client ID"}"#
            ),
            IpcReply::Close {
                code: Some(4000),
                message: Some("Invalid Client ID".into()),
            }
        );
        assert_eq!(parse_ipc_reply(Opcode::Ping, b"ping-nonce"), IpcReply::Ping(b"ping-nonce".to_vec()));
        assert_eq!(parse_ipc_reply(Opcode::Pong, b"pong-nonce"), IpcReply::Pong(b"pong-nonce".to_vec()));
        assert_eq!(
            parse_ipc_reply(Opcode::Close, b"{truncated"),
            IpcReply::Close { code: None, message: None }
        );
        assert_eq!(parse_ipc_reply(Opcode::Frame, b"\xff\xfe"), IpcReply::Other);

        // Large UTF-8 payload parses in linear time and preserves multibyte chars.
        let padding = "äöüß★".repeat(4000);
        let big = format!(r#"{{"cmd":"DISPATCH","data":{{"pad":"{padding}"}},"evt":"READY"}}"#);
        assert_eq!(parse_ipc_reply(Opcode::Frame, big.as_bytes()), IpcReply::Ready);
    }

    #[test]
    fn formatter_covers_modes_languages_and_field_clamping() {
        let ts = 1_765_500_000;

        let starting_en = format_activity(&PresenceSnapshot::default(), ts, PresenceLocale::En);
        assert_eq!(starting_en.details.as_deref(), Some("Starting up"));
        assert_eq!(starting_en.state, None);
        assert_eq!(starting_en.start_timestamp, Some(ts));

        let menu_de = format_activity(
            &PresenceSnapshot {
                mode: GameMode::MainMenu,
                ..Default::default()
            },
            ts,
            PresenceLocale::De,
        );
        assert_eq!(menu_de.details.as_deref(), Some("Hauptmenü"));

        let mission_en = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Ocean Beach".into()),
                region: Some("Vice City".into()),
                mission: Some("Gone Fishing".into()),
                chapter: Some(1),
                on_mission: true,
                character: Some(Character::Jason),
                wanted_level: 2,
                travel: Some(TravelMode::Driving),
                ..Default::default()
            },
            ts,
            PresenceLocale::En,
        );
        assert_eq!(mission_en.details.as_deref(), Some("Mission: Gone Fishing"));
        assert_eq!(mission_en.state.as_deref(), Some("Ocean Beach, Vice City · Jason"));

        let story_mission_de = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Vice Beach".into()),
                region: Some("Vice City".into()),
                chapter: Some(3),
                on_mission: true,
                character: Some(Character::JasonAndLucia),
                ..Default::default()
            },
            ts,
            PresenceLocale::De,
        );
        assert_eq!(story_mission_de.details.as_deref(), Some("Story-Mission · Kapitel 3"));
        assert_eq!(story_mission_de.state.as_deref(), Some("Vice Beach, Vice City · Jason & Lucia"));

        let wanted_de = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Starfish Island".into()),
                region: Some("Starfish Island".into()),
                character: Some(Character::Lucia),
                wanted_level: 7, // clamped to 6
                travel: Some(TravelMode::Driving),
                ..Default::default()
            },
            ts,
            PresenceLocale::De,
        );
        assert_eq!(wanted_de.details.as_deref(), Some("Gesucht ★★★★★★ · Im Fahrzeug"));
        assert_eq!(wanted_de.state.as_deref(), Some("Starfish Island · Lucia"));

        let racing_en = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Port Gellhorn".into()),
                activity: Some(ActivityKind::Racing),
                character: Some(Character::Jason),
                ..Default::default()
            },
            ts,
            PresenceLocale::En,
        );
        assert_eq!(racing_en.details.as_deref(), Some("Racing · Jason"));
        assert_eq!(racing_en.state.as_deref(), Some("Port Gellhorn"));

        let random_event_de = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Grassrivers".into()),
                random_event: true,
                character: Some(Character::Lucia),
                ..Default::default()
            },
            ts,
            PresenceLocale::De,
        );
        assert_eq!(random_event_de.details.as_deref(), Some("Zufallsereignis · Lucia"));
        assert_eq!(random_event_de.state.as_deref(), Some("Grassrivers"));

        for (travel, expected_en, expected_de) in [
            (TravelMode::OnFoot, "Jason · On foot", "Jason · Zu Fuß"),
            (TravelMode::Driving, "Jason · Driving", "Jason · Im Fahrzeug"),
            (TravelMode::Flying, "Jason · Flying", "Jason · In der Luft"),
            (TravelMode::Boating, "Jason · Boating", "Jason · Auf dem Wasser"),
            (TravelMode::Swimming, "Jason · Swimming", "Jason · Am Schwimmen"),
        ] {
            let snap = PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Leonida Keys".into()),
                character: Some(Character::Jason),
                travel: Some(travel),
                ..Default::default()
            };
            assert_eq!(format_activity(&snap, ts, PresenceLocale::En).details.as_deref(), Some(expected_en));
            assert_eq!(format_activity(&snap, ts, PresenceLocale::De).details.as_deref(), Some(expected_de));
        }

        let paused_mission_en = format_activity(
            &PresenceSnapshot {
                mode: GameMode::Paused,
                chapter: Some(2),
                on_mission: true,
                ..Default::default()
            },
            ts,
            PresenceLocale::En,
        );
        assert_eq!(paused_mission_en.details.as_deref(), Some("Paused"));
        assert_eq!(paused_mission_en.state.as_deref(), Some("Story Mission · Chapter 2"));

        let loading_de = format_activity(
            &PresenceSnapshot {
                mode: GameMode::Loading,
                chapter: Some(4),
                ..Default::default()
            },
            ts,
            PresenceLocale::De,
        );
        assert_eq!(loading_de.details.as_deref(), Some("Lädt Leonida"));
        assert_eq!(loading_de.state.as_deref(), Some("Kapitel 4"));

        let freeroam_en = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                ..Default::default()
            },
            ts,
            PresenceLocale::En,
        );
        assert_eq!(freeroam_en.details.as_deref(), Some("Exploring Leonida"));
        assert_eq!(freeroam_en.state.as_deref(), Some("Freeroam"));

        // 1-char fields are omitted; >128-char UTF-8 strings truncate cleanly with ellipsis.
        assert_eq!(clamp_discord_field("x"), None);
        let long = "Ä".repeat(140);
        let clamped = clamp_discord_field(&long).unwrap();
        assert_eq!(clamped.chars().count(), MAX_FIELD_CHARS);
        assert!(clamped.ends_with('…'));
    }

    #[test]
    fn throttle_deduplicates_coalesces_trailing_edge_and_resets_on_disconnect() {
        let t0 = Instant::now();
        let mut throttle = PresenceThrottle::new(Duration::from_secs(5));
        let a = format_activity(&PresenceSnapshot::default(), 100, PresenceLocale::En);
        let b = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Ocean Beach".into()),
                ..Default::default()
            },
            100,
            PresenceLocale::En,
        );
        let c = format_activity(
            &PresenceSnapshot {
                mode: GameMode::InWorld,
                district: Some("Downtown".into()),
                ..Default::default()
            },
            100,
            PresenceLocale::En,
        );

        // Initial state sends immediately.
        throttle.set_desired(a.clone());
        assert_eq!(throttle.poll_due(t0), Some(a.clone()));
        assert_eq!(throttle.poll_due(t0), None);
        assert_eq!(throttle.time_until_due(t0), None);

        // Identical resubmission is ignored.
        throttle.set_desired(a.clone());
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(10)), None);

        // Rapid B -> C within 5s coalesces to C and flushes at t0 + 5s.
        throttle.set_desired(b.clone());
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(1)), None);
        assert_eq!(throttle.time_until_due(t0 + Duration::from_secs(1)), Some(Duration::from_secs(4)));
        throttle.set_desired(c.clone());
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(4)), None);
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(5)), Some(c.clone()));

        // Reverting back to last_sent before interval elapses cancels pending send.
        throttle.set_desired(b);
        assert!(throttle.time_until_due(t0 + Duration::from_secs(6)).is_some());
        throttle.set_desired(c.clone());
        assert_eq!(throttle.time_until_due(t0 + Duration::from_secs(6)), None);
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(15)), None);

        // Disconnect clears sent tracking while keeping latest desired payload for instant re-send.
        throttle.on_disconnected();
        assert_eq!(throttle.time_until_due(t0 + Duration::from_secs(6)), Some(Duration::ZERO));
        assert_eq!(throttle.poll_due(t0 + Duration::from_secs(6)), Some(c));
    }
}
