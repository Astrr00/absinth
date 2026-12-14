use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::settings::{self, DEFAULT, SETTINGS};

pub const GAME_EXE: &str = "game_scarlett_master.exe";
pub const THEME_TOKENS: &[&str] = &[
    "bg",
    "bg-elevated",
    "surface",
    "surface-hover",
    "border",
    "border-strong",
    "fg",
    "fg-muted",
    "fg-subtle",
    "accent",
    "accent-fg",
    "ok",
    "warn",
    "danger",
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Paths {
    pub game_dir: PathBuf,
    pub larp_exe: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub bindings: PathBuf,
    pub shader_replace: PathBuf,
    /// Extra mods folder (`LARP_MODS_DIR`), searched before `mods` beside vodka.exe.
    pub mods_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayStationInput {
    #[default]
    Auto,
    Native,
    Sdl,
}

// Read the old checkbox only when the new selection is absent. A serde
// alias would reject configs containing both keys as a duplicate field.
mod ds_input {
    use super::PlayStationInput;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PlayStationInput, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SavedInput {
            ds_input: Option<PlayStationInput>,
            #[serde(default)]
            ds_prefer_native: bool,
        }
        let saved = SavedInput::deserialize(deserializer)?;
        Ok(saved.ds_input.unwrap_or(if saved.ds_prefer_native {
            PlayStationInput::Native
        } else {
            PlayStationInput::Auto
        }))
    }

    pub fn serialize<S: Serializer>(mode: &PlayStationInput, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map([("dsInput", mode)])
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchOptions {
    pub console: String,
    pub resolution: String,
    pub skip_intro: bool,
    pub stream_budget: Option<u64>,
    pub card_budget: Option<u64>,
    pub kept_mips_mb: Option<u64>,
    pub ultimate_edition: bool,
    pub vice_city_pack: bool,
    pub dlss_preset: String,
    pub dlss_int8: String,
    pub rt: String,
    pub auto_mip_bias: bool,
    pub mip_bias: Option<f32>,
    pub anisotropy: String,
    pub frame_generation_ui: bool,
    pub subrender_workers: u8,
    pub lazy_pipelines: bool,
    pub prepare_mode: String,
    pub perf_overlay: bool,
    pub perf_overlay_pos: String,
    pub perf_overlay_opacity: u8,
    #[serde(default = "default_perf_overlay_loc")]
    pub perf_overlay_loc: String,
    pub hide_pipeline_banner: bool,
    pub auto_minimize: bool,
    /// Start the game as `larp.exe` (a hard link to absinth.exe) so recorders
    /// that identify games by image name, such as Medal, recognize it.
    pub recording_alias: bool,
    pub game_language: String,
    pub monitor: String,
    pub ultrawide: bool,
    pub photo_export: bool,
    pub disable_native_mods: bool,
    // Retain an old VSync preference only until its settings.ini is writable.
    #[serde(rename = "vsync", skip_serializing_if = "Option::is_none")]
    pub legacy_vsync: Option<bool>,
    pub async_compute: bool,
    pub weather_fix: bool,
    /// Rain fix (`LARP_RAIN_FIX`): wet weathers rain.
    pub rain_fix: bool,
    pub discord_rpc: bool,
    pub gpu_crash_diagnostics: bool,
    #[serde(flatten, with = "ds_input")]
    pub ds_input: PlayStationInput,
    pub ds_triggers: bool,
    pub ds_trigger_strength: String,
    pub ds_lightbar: String,
    pub ds_haptics: bool,
    pub dstorage_cache_gb: Option<u64>,
    pub use_mfg_unlocker: bool,
    pub mfg_unlocker: PathBuf,
    /// Start the game when a shader preparation started in the launcher succeeds (the frontend starts it).
    pub play_after_shaders: bool,
    /// Optional ID of the currently applied one-click graphics profile.
    pub active_graphics_profile: Option<String>,
    /// Optional Xbox-style chime when an achievement unlocks in-game (`LARP_ACHIEVEMENT_SOUND`).
    #[serde(default = "default_true")]
    pub achievement_sound: bool,
    /// Experimental Stage-1 Free-Roam Co-op mode (`off`, `host`, `join`, `loopback`).
    #[serde(default = "default_coop_mode")]
    pub coop_mode: String,
    /// Host IPv4/hostname to join when `coop_mode == "join"` (`LARP_COOP_ADDR`).
    #[serde(default = "default_coop_addr")]
    pub coop_addr: String,
    /// UDP port for Co-op sync (`LARP_COOP_PORT`).
    #[serde(default = "default_coop_port")]
    pub coop_port: u16,
    /// Display name shown to peers in the Co-op HUD (`LARP_COOP_NAME`).
    #[serde(default)]
    pub coop_name: String,
    /// Sync host game clock & weather to connected clients (`LARP_COOP_SYNC_WORLD`).
    #[serde(default = "default_true")]
    pub coop_sync_world: bool,
    /// Show the live Co-op peer/status HUD overlay in-game (`LARP_COOP_HUD`).
    #[serde(default = "default_true")]
    pub coop_hud: bool,
    /// Automatically create a rolling ZIP backup of active saves before launching Play.
    #[serde(default = "default_true")]
    pub auto_save_backup: bool,
    /// Number of rolling auto-save backups to retain (1..=10).
    #[serde(default = "default_auto_save_backup_keep")]
    pub auto_save_backup_keep: u8,
    /// Custom environment variables (Settings -> Advanced), one `KEY=VALUE` line each, as typed:
    /// `#` comments and blank lines are kept. Checked by [`custom_env`].
    pub custom_env: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_auto_save_backup_keep() -> u8 {
    DEFAULT_AUTO_SAVE_BACKUP_KEEP
}

fn default_perf_overlay_loc() -> String {
    "off".into()
}

fn default_coop_mode() -> String {
    "off".into()
}

fn default_coop_addr() -> String {
    "127.0.0.1".into()
}

fn default_coop_port() -> u16 {
    DEFAULT_COOP_PORT
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            console: "series-s".into(),
            resolution: DEFAULT.into(),
            skip_intro: true,
            stream_budget: None,
            card_budget: None,
            kept_mips_mb: None,
            ultimate_edition: false,
            vice_city_pack: false,
            dlss_preset: DEFAULT.into(),
            dlss_int8: "off".into(),
            rt: "hardware".into(),
            auto_mip_bias: false,
            mip_bias: None,
            anisotropy: DEFAULT.into(),
            frame_generation_ui: false,
            subrender_workers: 8,
            lazy_pipelines: false,
            prepare_mode: "full".into(),
            perf_overlay: false,
            perf_overlay_pos: "top-left".into(),
            perf_overlay_opacity: 85,
            perf_overlay_loc: default_perf_overlay_loc(),
            hide_pipeline_banner: false,
            auto_minimize: true,
            recording_alias: false,
            game_language: "auto".into(),
            monitor: "auto".into(),
            ultrawide: false,
            photo_export: true,
            disable_native_mods: false,
            legacy_vsync: None,
            async_compute: true,
            weather_fix: false,
            rain_fix: false,
            discord_rpc: true,
            gpu_crash_diagnostics: false,
            ds_input: PlayStationInput::Auto,
            ds_triggers: true,
            ds_trigger_strength: "strong".into(),
            ds_lightbar: "dynamic".into(),
            ds_haptics: true,
            dstorage_cache_gb: None,
            use_mfg_unlocker: true,
            mfg_unlocker: PathBuf::new(),
            play_after_shaders: false,
            active_graphics_profile: None,
            achievement_sound: true,
            coop_mode: default_coop_mode(),
            coop_addr: default_coop_addr(),
            coop_port: DEFAULT_COOP_PORT,
            coop_name: String::new(),
            coop_sync_world: true,
            coop_hud: true,
            auto_save_backup: true,
            auto_save_backup_keep: DEFAULT_AUTO_SAVE_BACKUP_KEEP,
            custom_env: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Theme {
    pub preset: String,
    pub colors: settings::Values,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            preset: "ember".into(),
            colors: Default::default(),
        }
    }
}

/// Use the Windows display language, which may differ from the regional format.
pub fn system_language() -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
        let mut name = [0u16; 85];
        // SAFETY: the default sort ID is zero. The binding supplies the buffer length.
        let n = unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), Some(&mut name), 0) };
        if n > 1 {
            return String::from_utf16(&name[..n as usize - 1]).ok();
        }
    }
    None
}

fn default_language() -> String {
    "auto".into()
}

pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "auto", "ar", "en", "zh-CN", "zh-TW", "es", "pt-BR", "fr", "de", "ru", "it", "pl", "tr", "ko",
];

pub const SUPPORTED_GAME_LANGUAGES: &[&str] = &[
    "auto", "en-US", "fr-FR", "de-DE", "it-IT", "es-ES", "es-MX", "pt-BR", "pt-PT", "ru-RU",
    "pl-PL", "ko-KR", "zh-CN", "zh-TW",
];

pub const SUPPORTED_OVERLAY_POSITIONS: &[&str] = &[
    "top-left",
    "top-right",
    "bottom-left",
    "bottom-right",
];
pub const SUPPORTED_OVERLAY_LOCATIONS: &[&str] = &["off", "district", "coords"];
pub const MIN_OVERLAY_OPACITY: u8 = 25;
pub const MAX_OVERLAY_OPACITY: u8 = 100;
pub const SUPPORTED_COOP_MODES: &[&str] = &["off", "host", "join", "loopback"];
pub const DEFAULT_COOP_PORT: u16 = 27060;
pub const DEFAULT_AUTO_SAVE_BACKUP_KEEP: u8 = 5;
pub const MIN_AUTO_SAVE_BACKUP_KEEP: u8 = crate::save_backup::MIN_AUTO_BACKUPS as u8;
pub const MAX_AUTO_SAVE_BACKUP_KEEP: u8 = crate::save_backup::MAX_AUTO_BACKUPS as u8;

/// The launcher window as it was last left (#1150). The frontend saves it.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct WindowState {
    pub maximized: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    pub paths: Paths,
    pub launch: LaunchOptions,
    pub theme: Theme,
    #[serde(default = "default_language")]
    pub language: String,
    pub window: WindowState,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            paths: Paths::default(),
            launch: LaunchOptions::default(),
            theme: Theme::default(),
            language: default_language(),
            window: WindowState::default(),
        }
    }
}

/// Reads the saved window state before the window exists. Unlike [`Config::load`] it never
/// migrates or rewrites the file, and anything unreadable means a normal window.
pub fn saved_maximized(base: &Path) -> bool {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Saved {
        window: WindowState,
    }
    fs::read(base.join("launcher-config.json"))
        .ok()
        .and_then(|bytes| {
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            serde_json::from_slice::<Saved>(json).ok()
        })
        .is_some_and(|saved| saved.window.maximized)
}

/// Saves the window state alone (#1150), onto the file as it is now. The frontend's copy of the
/// other settings can be older than the file (a second launcher) or the defaults (a file that
/// did not load), so it is never written for this. A missing file starts from the first-run
/// defaults, which [`Config::load`] returns for it. A file that does not read, parse or validate
/// is left as it is: like [`saved_maximized`], this never migrates or repairs it.
pub fn save_window_state(base: &Path, maximized: bool) -> Result<()> {
    let mut config = match fs::read(base.join("launcher-config.json")) {
        Ok(bytes) => {
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            let Ok(config) = serde_json::from_slice::<Config>(json) else {
                return Ok(());
            };
            config
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::initial(base),
        Err(_) => return Ok(()),
    };
    if config.window.maximized == maximized || config.validate().is_err() {
        return Ok(());
    }
    config.window.maximized = maximized;
    config.save(base)
}

/// The launcher sets these to read the game's progress output, so the custom list cannot.
pub const RESERVED_ENV_KEYS: &[&str] = &["LARP_LOG", "NO_COLOR"];

/// The launcher sets these from its own folder and file settings (`process::prepare_command`)
/// and shows and edits what they point to: settings.ini, saves, the crash log, key bindings,
/// mods. A custom value would make the game use other files, so the custom list cannot set them.
pub const PATH_ENV_KEYS: &[&str] = &[
    "LARP_GAME_DIR",
    "LARP_DATA_DIR",
    "LARP_CACHE_DIR",
    "LARP_SHADER_REPLACE",
    "LARP_MNK_BINDINGS",
    "LARP_MODS_DIR",
];

/// Checks the custom environment lines and returns their `(name, value)` pairs in order.
/// Blank lines and lines starting with `#` are skipped. Every other line must be `KEY=VALUE`
/// with a name of ASCII letters, digits and `_` that does not start with a digit. Names are
/// compared without case, as Windows does, so each may appear once. No line may hold a line
/// break. The frontend checks the same rules in `customEnv.ts`.
pub fn custom_env(lines: &[String]) -> Result<Vec<(&str, &str)>> {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        match env_line(line, &pairs) {
            Ok(pair) => pairs.extend(pair),
            Err(problem) => anyhow::bail!("Environment variables, line {}: {problem}", index + 1),
        }
    }
    Ok(pairs)
}

fn env_line<'a>(
    line: &'a str,
    earlier: &[(&str, &str)],
) -> Result<Option<(&'a str, &'a str)>, String> {
    let line = line.trim_ascii();
    // The text box shows a line break as two lines, which would not run as shown.
    if line.contains(['\r', '\n']) {
        return Err("use one KEY=VALUE per line".into());
    }
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let Some((key, value)) = line.split_once('=') else {
        return Err("use KEY=VALUE".into());
    };
    let (key, value) = (key.trim_ascii(), value.trim_ascii());
    if key.is_empty() {
        return Err("use KEY=VALUE".into());
    }
    if value.contains('\0') {
        return Err("values cannot contain NUL characters".into());
    }
    let mut bytes = key.bytes();
    let valid = bytes
        .next()
        .is_some_and(|first| first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric());
    if !valid {
        return Err(format!("{key} is not a valid name"));
    }
    if RESERVED_ENV_KEYS
        .iter()
        .any(|reserved| key.eq_ignore_ascii_case(reserved))
    {
        return Err(format!("{key} cannot be changed because the launcher needs it to read the game's progress"));
    }
    if PATH_ENV_KEYS.iter().any(|path| key.eq_ignore_ascii_case(path)) {
        return Err(format!("{key} comes from the launcher's own settings and cannot be changed here"));
    }
    if earlier.iter().any(|(seen, _)| seen.eq_ignore_ascii_case(key)) {
        return Err(format!("{key} is set more than once"));
    }
    Ok(Some((key, value)))
}

/// Comments out the lines [`custom_env`] rejects, so a hand-edited list cannot block every save.
fn comment_out_rejected_env(lines: &mut [String]) -> bool {
    let mut rejected = Vec::new();
    {
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            match env_line(line, &pairs) {
                Ok(pair) => pairs.extend(pair),
                Err(_) => rejected.push(index),
            }
        }
    }
    for &index in &rejected {
        lines[index].insert_str(0, "# ");
    }
    !rejected.is_empty()
}

/// Splits the lines of a hand-edited list that hold line breaks, as the text box shows them
/// (CRLF, CR and LF each end a line), so each part is checked and run as the line it looks like.
fn split_env_lines(lines: &mut Vec<String>) -> bool {
    if !lines.iter().any(|line| line.contains(['\r', '\n'])) {
        return false;
    }
    let mut split = Vec::with_capacity(lines.len());
    for line in lines.iter() {
        split.extend(line.replace("\r\n", "\n").split(['\r', '\n']).map(str::to_owned));
    }
    *lines = split;
    true
}

impl Config {
    pub fn initial(base: &Path) -> Self {
        let from_env = |key| {
            env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let cwd = env::current_dir().ok();
        let launcher = env::current_exe().ok();
        let beside = launcher.as_deref().and_then(Path::parent);
        let game_dir = from_env("LARP_GAME_DIR")
            .or_else(|| {
                [cwd.as_deref(), beside, beside.and_then(Path::parent)]
                    .into_iter()
                    .flatten()
                    .find(|dir| dir.join(GAME_EXE).is_file())
                    .map(Path::to_owned)
            })
            .unwrap_or_default();
        let larp_exe = [beside, cwd.as_deref(), Some(game_dir.as_path())]
            .into_iter()
            .flatten()
            .filter(|dir| !dir.as_os_str().is_empty())
            .flat_map(|dir| {
                [
                    dir.join("absinth.exe"),
                    dir.join("bin").join("absinth.exe"),
                    dir.join("vodka.exe"),
                    dir.join("bin").join("vodka.exe"),
                    dir.join("larp.exe"),
                    dir.join("bin").join("larp.exe"),
                ]
            })
            .find(|file| file.is_file())
            .unwrap_or_default();
        let bindings = from_env("LARP_MNK_BINDINGS").unwrap_or_else(|| {
            let file = game_dir.join("bindings.ini");
            if file.is_absolute() && file.is_file() {
                file
            } else {
                PathBuf::new()
            }
        });
        let data_dir = from_env("LARP_DATA_DIR")
            .or_else(|| existing_subdir(&game_dir, "data"))
            .or_else(|| beside.and_then(|dir| existing_subdir(dir, "data")))
            .unwrap_or_else(|| base.join("data"));
        // A portable install keeps its cache beside the launcher (#709).
        let cache_dir = from_env("LARP_CACHE_DIR")
            .or_else(|| beside.and_then(|dir| existing_subdir(dir, "cache")))
            .unwrap_or_else(|| base.join("cache"));
        Self {
            paths: Paths {
                game_dir,
                larp_exe,
                data_dir,
                bindings,
                cache_dir,
                shader_replace: from_env("LARP_SHADER_REPLACE").unwrap_or_default(),
                mods_dir: PathBuf::new(),
            },
            ..Self::default()
        }
    }

    pub fn load(base: &Path) -> Result<Self> {
        let path = base.join("launcher-config.json");
        match fs::read(&path) {
            Ok(bytes) => {
                // serde_json rejects a UTF-8 byte order mark, which Windows editors add.
                let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
                let mut config: Self = serde_json::from_slice(json)
                    .with_context(|| format!("Reading {}", path.display()))?;
                let beside = env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_owned));
                let mut dirty = migrate_core_exe(&mut config.paths, beside.as_deref());
                // allowTearing was true by default. It cannot tell us whether
                // a player has VRR enabled. Only migrate the VSync opt-in.
                if let Some(vsync) = config.launch.legacy_vsync
                    && (!vsync || settings::migrate_vsync(&config.paths.data_dir).is_ok())
                {
                    config.launch.legacy_vsync = None;
                    dirty = true;
                }
                let clamped = config.launch.subrender_workers.clamp(5, 8);
                if clamped != config.launch.subrender_workers {
                    config.launch.subrender_workers = clamped;
                    dirty = true;
                }
                if config.launch.rt != "hardware" {
                    config.launch.rt = "hardware".into();
                    dirty = true;
                }
                if !SUPPORTED_LANGUAGES.contains(&config.language.as_str()) {
                    config.language = default_language();
                    dirty = true;
                }
                if !SUPPORTED_GAME_LANGUAGES.contains(&config.launch.game_language.as_str()) {
                    config.launch.game_language = "auto".into();
                    dirty = true;
                }
                let trimmed_monitor = config.launch.monitor.trim();
                if trimmed_monitor.is_empty()
                    || trimmed_monitor.contains(['\0', '\r', '\n'])
                    || trimmed_monitor.len() > 128
                {
                    if config.launch.monitor != "auto" {
                        config.launch.monitor = "auto".into();
                        dirty = true;
                    }
                } else if trimmed_monitor != config.launch.monitor {
                    config.launch.monitor = trimmed_monitor.to_owned();
                    dirty = true;
                }
                if !SUPPORTED_OVERLAY_POSITIONS.contains(&config.launch.perf_overlay_pos.as_str()) {
                    let normalized = config.launch.perf_overlay_pos.trim().to_ascii_lowercase();
                    config.launch.perf_overlay_pos = if SUPPORTED_OVERLAY_POSITIONS.contains(&normalized.as_str()) {
                        normalized
                    } else {
                        "top-left".into()
                    };
                    dirty = true;
                }
                let clamped_opacity = config
                    .launch
                    .perf_overlay_opacity
                    .clamp(MIN_OVERLAY_OPACITY, MAX_OVERLAY_OPACITY);
                if clamped_opacity != config.launch.perf_overlay_opacity {
                    config.launch.perf_overlay_opacity = clamped_opacity;
                    dirty = true;
                }
                if !SUPPORTED_OVERLAY_LOCATIONS.contains(&config.launch.perf_overlay_loc.as_str()) {
                    let normalized = config.launch.perf_overlay_loc.trim().to_ascii_lowercase();
                    config.launch.perf_overlay_loc =
                        if SUPPORTED_OVERLAY_LOCATIONS.contains(&normalized.as_str()) {
                            normalized
                        } else {
                            default_perf_overlay_loc()
                        };
                    dirty = true;
                }
                if !SUPPORTED_COOP_MODES.contains(&config.launch.coop_mode.as_str()) {
                    let normalized = config.launch.coop_mode.trim().to_ascii_lowercase();
                    config.launch.coop_mode = if SUPPORTED_COOP_MODES.contains(&normalized.as_str()) {
                        normalized
                    } else {
                        default_coop_mode()
                    };
                    dirty = true;
                }
                if config.launch.coop_port == 0 {
                    config.launch.coop_port = DEFAULT_COOP_PORT;
                    dirty = true;
                }
                let trimmed_addr = config.launch.coop_addr.trim();
                if trimmed_addr.contains(['\0', '\r', '\n']) || trimmed_addr.len() > 128 {
                    config.launch.coop_addr = default_coop_addr();
                    dirty = true;
                } else if trimmed_addr != config.launch.coop_addr {
                    config.launch.coop_addr = trimmed_addr.to_owned();
                    dirty = true;
                }
                let trimmed_name = config.launch.coop_name.trim();
                if trimmed_name.contains(['\0', '\r', '\n']) || trimmed_name.chars().count() > 24 {
                    config.launch.coop_name = trimmed_name
                        .chars()
                        .filter(|c| !matches!(c, '\0' | '\r' | '\n'))
                        .take(24)
                        .collect();
                    dirty = true;
                } else if trimmed_name != config.launch.coop_name {
                    config.launch.coop_name = trimmed_name.to_owned();
                    dirty = true;
                }
                let clamped_backups = config
                    .launch
                    .auto_save_backup_keep
                    .clamp(MIN_AUTO_SAVE_BACKUP_KEEP, MAX_AUTO_SAVE_BACKUP_KEEP);
                if clamped_backups != config.launch.auto_save_backup_keep {
                    config.launch.auto_save_backup_keep = clamped_backups;
                    dirty = true;
                }
                if split_env_lines(&mut config.launch.custom_env) {
                    dirty = true;
                }
                if comment_out_rejected_env(&mut config.launch.custom_env) {
                    dirty = true;
                }
                if dirty {
                    let _ = config.save(base);
                }
                Ok(config)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::initial(base)),
            Err(error) => Err(error).with_context(|| format!("Opening {}", path.display())),
        }
    }

    pub fn save(&self, base: &Path) -> Result<()> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        settings::atomic_write(&base.join("launcher-config.json"), &bytes)
    }

    pub fn validate(&self) -> Result<()> {
        let options = &self.launch;
        ensure!(
            matches!(options.console.as_str(), "series-x" | "series-s"),
            "Choose a console"
        );
        ensure!(
            options.resolution == DEFAULT
                || SETTINGS.iter().any(|def| {
                    def.key == "resolution"
                        && def
                            .choices
                            .iter()
                            .any(|choice| choice.text == options.resolution)
                }),
            "Choose a supported resolution"
        );
        ensure!(
            matches!(
                options.dlss_preset.as_str(),
                "default" | "M" | "L" | "K" | "J" | "E" | "D" | "C" | "B" | "A"
            ),
            "Choose a supported DLSS preset"
        );
        ensure!(
            matches!(
                options.dlss_int8.as_str(),
                "off"
                    | "auto-precision"
                    | "auto-performance"
                    | "m-int8"
                    | "m-perf"
                    | "l-int8"
                    | "l-perf"
            ),
            "Choose a supported DLSS INT8 mode"
        );
        ensure!(
            matches!(options.rt.as_str(), "hardware" | "off"),
            "Choose a ray tracing mode"
        );
        ensure!(
            SUPPORTED_LANGUAGES.contains(&self.language.as_str()),
            "Choose a supported launcher language"
        );
        ensure!(
            SUPPORTED_GAME_LANGUAGES.contains(&options.game_language.as_str()),
            "Choose a supported game language"
        );
        ensure!(
            !options.monitor.contains(['\0', '\r', '\n']) && options.monitor.len() <= 128,
            "Invalid monitor selection"
        );
        ensure!(
            SUPPORTED_OVERLAY_POSITIONS.contains(&options.perf_overlay_pos.as_str()),
            "Choose a supported overlay position"
        );
        ensure!(
            (MIN_OVERLAY_OPACITY..=MAX_OVERLAY_OPACITY).contains(&options.perf_overlay_opacity),
            "Overlay opacity must be between 25 and 100"
        );
        ensure!(
            SUPPORTED_OVERLAY_LOCATIONS.contains(&options.perf_overlay_loc.as_str()),
            "Choose a supported overlay location mode"
        );
        ensure!(
            options.mip_bias.is_none_or(f32::is_finite),
            "Mip bias must be a finite number"
        );
        ensure!(
            options
                .active_graphics_profile
                .as_deref()
                .is_none_or(|id| !id.contains(['\0', '\r', '\n']) && id.chars().count() <= 128),
            "Invalid graphics profile selection"
        );
        ensure!(
            SUPPORTED_COOP_MODES.contains(&options.coop_mode.as_str()),
            "Choose a supported Co-op mode"
        );
        ensure!(
            options.coop_port >= 1,
            "Co-op UDP port must be between 1 and 65535"
        );
        ensure!(
            !options.coop_addr.contains(['\0', '\r', '\n']) && options.coop_addr.len() <= 128,
            "Invalid Co-op host address"
        );
        ensure!(
            !options.coop_name.contains(['\0', '\r', '\n']) && options.coop_name.chars().count() <= 24,
            "Co-op player name must be at most 24 characters"
        );
        ensure!(
            (MIN_AUTO_SAVE_BACKUP_KEEP..=MAX_AUTO_SAVE_BACKUP_KEEP)
                .contains(&options.auto_save_backup_keep),
            "Auto-save backup retention must be between 1 and 10"
        );
        ensure!(
            matches!(options.anisotropy.as_str(), "default" | "2" | "4" | "8" | "16"),
            "Choose Default, 2×, 4×, 8× or 16× for anisotropic filtering."
        );
        ensure!(
            matches!(options.prepare_mode.as_str(), "full" | "balanced" | "fast"),
            "Choose a supported shader preparation mode"
        );
        ensure!(
            (5..=8).contains(&options.subrender_workers),
            "Subrender workers must be between 5 and 8"
        );
        for (label, value) in [
            ("Stream budget", options.stream_budget),
            ("Card budget", options.card_budget),
        ] {
            ensure!(
                value.is_none_or(|amount| (1..=(u64::MAX >> 20)).contains(&amount)),
                "{label} must be a positive number of MB"
            );
        }
        ensure!(
            options
                .dstorage_cache_gb
                .is_none_or(|amount| amount <= (u64::MAX >> 30)),
            "DirectStorage cache cap is too large"
        );
        custom_env(&options.custom_env)?;
        ensure!(
            matches!(
                self.theme.preset.as_str(),
                "ember" | "obsidian" | "paper" | "zinc" | "chalk"
            ),
            "Unknown theme"
        );
        for (key, value) in &self.theme.colors {
            let digits = value.strip_prefix('#').unwrap_or("");
            ensure!(
                THEME_TOKENS.contains(&key.as_str())
                    && digits.len() == 6
                    && digits.bytes().all(|digit| digit.is_ascii_hexdigit()),
                "Invalid theme color {key}"
            );
        }
        Ok(())
    }
}

pub fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Choose an absolute path");
    // Keep the user-facing Windows path syntax for arguments and environment variables.
    Ok(path.to_owned())
}

pub(crate) fn is_in_source_tree(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".larp-root").is_file())
}

pub fn writable_dir(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    let parent = path
        .ancestors()
        .find(|dir| dir.exists())
        .context("This drive does not exist")?;
    let resolved = parent.canonicalize()?;
    ensure!(resolved.is_dir(), "{} is a file", parent.display());
    ensure!(
        !is_in_source_tree(&resolved),
        "Choose a folder outside the LARP source tree"
    );
    Ok(path)
}

/// `<dir>/<name>` when `dir` is absolute and already holds that folder:
/// the `data` and `cache` folders of a packaged or portable install.
fn existing_subdir(dir: &Path, name: &str) -> Option<PathBuf> {
    let sub = dir.join(name);
    (sub.is_absolute() && sub.is_dir()).then_some(sub)
}

pub fn data_dir(path: &Path) -> Result<PathBuf> {
    let dir = writable_dir(path)?;
    writable_dir(&dir.join("7952987A"))?;
    Ok(dir)
}

/// A custom runner may have any name, including in the title directory.
/// Check both the saved name and the file it points at before launching (#1456).
pub fn validate_runner_target(path: &Path) -> Result<()> {
    let resolved = path.canonicalize().ok();
    check_runner_names(path, resolved.as_deref())
}

fn check_runner_names(path: &Path, resolved: Option<&Path>) -> Result<()> {
    const LAUNCHER: &str =
        "That is the launcher itself (vodka-launcher.exe). Select vodka.exe instead.";
    for candidate in std::iter::once(path).chain(resolved) {
        if let Some(name) = candidate.file_name() {
            ensure!(
                !name.eq_ignore_ascii_case(GAME_EXE),
                "Select the VODKA executable (vodka.exe)"
            );
            ensure!(
                !name.eq_ignore_ascii_case("absinth-launcher.exe")
                    && !name.eq_ignore_ascii_case("vodka-launcher.exe")
                    && !name.eq_ignore_ascii_case("larp-launcher.exe"),
                LAUNCHER
            );
        }
    }
    if let Some(given) = resolved
        && let Ok(current) = env::current_exe().and_then(|p| p.canonicalize())
    {
        ensure!(given != current, LAUNCHER);
    }
    Ok(())
}

pub fn validate_path(key: &str, path: &Path) -> Result<()> {
    match key {
        "gameDir" => {
            ensure!(
                absolute(path)?.join(GAME_EXE).is_file(),
                "Select the folder containing {GAME_EXE}"
            );
        }
        "larpExe" => {
            ensure!(
                absolute(path)?.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
                "Select the VODKA executable (vodka.exe)"
            );
            validate_runner_target(path)?;
        }
        "dataDir" => {
            data_dir(path)?;
        }
        "cacheDir" => {
            writable_dir(path)?;
        }
        "modsDir" => {
            ensure!(
                path.as_os_str().is_empty() || absolute(path)?.is_dir(),
                "Select a mods folder"
            );
        }
        "shaderReplace" => {
            ensure!(
                path.as_os_str().is_empty() || absolute(path)?.is_dir(),
                "Select a shader replacement folder"
            );
        }
        "bindings" | "mfgUnlocker" => {
            let ext = if key == "bindings" { "ini" } else { "dll" };
            ensure!(
                path.as_os_str().is_empty()
                    || (absolute(path)?.is_file()
                        && path
                            .extension()
                            .is_some_and(|given| given.eq_ignore_ascii_case(ext))),
                "Select an existing .{ext} file"
            );
        }
        _ => anyhow::bail!("Unknown path field"),
    }
    Ok(())
}

pub fn migrate_core_exe(paths: &mut Paths, beside: Option<&Path>) -> bool {
    let is_legacy_name = paths
        .larp_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("larp.exe") || n.eq_ignore_ascii_case("vodka.exe"));
    if is_legacy_name
        && let Some(parent) = paths.larp_exe.parent()
    {
        let sibling = parent.join("absinth.exe");
        if sibling.is_file() {
            paths.larp_exe = sibling;
            return true;
        }
    }
    if (paths.larp_exe.as_os_str().is_empty() || !paths.larp_exe.is_file())
        && let Some(dir) = beside
    {
        let beside_absinth = dir.join("absinth.exe");
        if beside_absinth.is_file() {
            paths.larp_exe = beside_absinth;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_check_uses_both_selected_and_resolved_names() {
        let alias = Path::new("custom-runner.exe");
        let game = Path::new(GAME_EXE);
        let launcher = Path::new("VODKA-Launcher.exe");
        assert!(check_runner_names(alias, Some(game)).is_err());
        assert!(check_runner_names(game, Some(alias)).is_err());
        assert!(check_runner_names(alias, Some(launcher)).is_err());
        assert!(check_runner_names(launcher, None).is_err());
        assert!(check_runner_names(alias, Some(Path::new("vodka.exe"))).is_ok());
    }

    #[test]
    fn playstation_input_migrates_the_checkbox_and_round_trips_one_choice() {
        use PlayStationInput::{Auto, Native, Sdl};
        for (json, expected) in [
            (r#"{}"#, Auto),
            (r#"{"launch":{}}"#, Auto),
            (r#"{"launch":{"dsPreferNative":false}}"#, Auto),
            (r#"{"launch":{"dsPreferNative":true}}"#, Native),
            (r#"{"launch":{"dsPreferNative":true,"dsInput":"sdl"}}"#, Sdl),
            (r#"{"launch":{"dsInput":"auto","dsPreferNative":true}}"#, Auto),
        ] {
            let config: Config = serde_json::from_str(json).unwrap();
            assert_eq!(config.launch.ds_input, expected);
        }
        let mut config = Config::default();
        config.launch.ds_triggers = false;
        config.launch.ds_haptics = false;
        config.launch.ds_trigger_strength = "weak".into();
        config.launch.ds_lightbar = "amber".into();
        for (mode, value) in [(Native, "native"), (Sdl, "sdl"), (Auto, "auto")] {
            config.launch.ds_input = mode;
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["dsInput"], value);
            assert!(saved["launch"].get("dsPreferNative").is_none());
            assert_eq!(serde_json::from_value::<Config>(saved).unwrap(), config);
        }
    }

    #[test]
    fn old_configs_keep_full_preparation_and_modes_round_trip() {
        let mut config: Config = serde_json::from_str(r#"{"launch": {"lazyPipelines": true}}"#).unwrap();
        assert_eq!(config.launch.prepare_mode, "full");
        for mode in ["fast", "balanced", "full"] {
            config.launch.prepare_mode = mode.into();
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["prepareMode"], mode);
            let restored = serde_json::from_value::<Config>(saved).unwrap();
            assert_eq!(restored.launch.prepare_mode, mode);
            assert!(restored.launch.lazy_pipelines);
        }
        config.launch.prepare_mode = "unsupported".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn dlss_int8_defaults_to_off_and_validates_modes() {
        let mut config: Config =
            serde_json::from_str(r#"{"launch": {"dlssPreset": "K"}}"#).unwrap();
        assert_eq!(config.launch.dlss_int8, "off");
        for mode in [
            "off",
            "auto-precision",
            "auto-performance",
            "m-int8",
            "m-perf",
            "l-int8",
            "l-perf",
        ] {
            config.launch.dlss_int8 = mode.into();
            config.validate().unwrap();
        }
        config.launch.dlss_int8 = "unsupported".into();
        assert_eq!(
            config.validate().unwrap_err().to_string(),
            "Choose a supported DLSS INT8 mode"
        );
    }

    #[test]
    fn launcher_language_follows_windows_unless_explicitly_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        for (json, expected) in [
            ("{}", "auto"),
            (r#"{"language":"en"}"#, "en"),
            (r#"{"language":"ar"}"#, "ar"),
            (r#"{"language":"unknown"}"#, "auto"),
        ] {
            fs::write(&path, json).unwrap();
            let config = Config::load(dir.path()).unwrap();
            assert_eq!(config.language, expected);
            assert_eq!(config.launch.game_language, "auto");
            config.validate().unwrap();
        }
    }

    #[test]
    fn loads_a_config_saved_with_a_utf8_bom() {
        // Windows PowerShell and older Notepad write UTF-8 with a byte order mark.
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("launcher-config.json"),
            "\u{feff}{\"language\":\"de\",\"launch\":{\"console\":\"series-x\"}}",
        )
        .unwrap();
        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.language, "de");
        assert_eq!(loaded.launch.console, "series-x");
    }

    #[test]
    fn migrates_legacy_rt_off_to_hardware() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("launcher-config.json"),
            r#"{"launch": {"rt": "off"}}"#,
        )
        .unwrap();
        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.launch.rt, "hardware");
    }

    #[test]
    fn migrates_legacy_larp_and_vodka_exe_to_absinth_exe() {
        let dir = tempfile::tempdir().unwrap();
        let vodka = dir.path().join("vodka.exe");
        let absinth = dir.path().join("absinth.exe");
        fs::write(&vodka, b"old").unwrap();
        // Without Absinth beside it, a selected VODKA build stays selected.
        let mut paths = Paths {
            larp_exe: vodka.clone(),
            ..Paths::default()
        };
        assert!(!migrate_core_exe(&mut paths, None));
        assert_eq!(paths.larp_exe, vodka);
        fs::write(&absinth, b"new").unwrap();
        for legacy in ["larp.exe", "vodka.exe"] {
            let legacy = dir.path().join(legacy);
            fs::write(&legacy, b"old").unwrap();
            let mut paths = Paths {
                larp_exe: legacy,
                ..Paths::default()
            };
            assert!(migrate_core_exe(&mut paths, None));
            assert_eq!(paths.larp_exe, absinth);
        }
        // A config pointing into a renamed folder finds Absinth beside the launcher.
        let mut paths = Paths {
            larp_exe: dir.path().join("VODKA").join("vodka.exe"),
            ..Paths::default()
        };
        assert!(migrate_core_exe(&mut paths, Some(dir.path())));
        assert_eq!(paths.larp_exe, absinth);
    }

    #[test]
    fn config_round_trips_paths_launch_and_palette() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::initial(dir.path());
        config.launch.resolution = "2560x1440".into();
        config.launch.card_budget = Some(6144);
        config.theme.preset = "paper".into();
        config
            .theme
            .colors
            .insert("accent".into(), "#333333".into());
        config.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap(), config);
        config
            .theme
            .colors
            .insert("accent".into(), "#xyzxyz".into());
        assert!(config.save(dir.path()).is_err());
        assert_eq!(
            Config::load(dir.path()).unwrap().theme.colors["accent"],
            "#333333"
        );
    }

    #[test]
    fn existing_subdir_finds_portable_folders_only_when_present() {
        let install = tempfile::tempdir().unwrap();
        fs::create_dir(install.path().join("cache")).unwrap();
        fs::write(install.path().join("data"), b"").unwrap();

        assert_eq!(
            existing_subdir(install.path(), "cache"),
            Some(install.path().join("cache"))
        );
        assert_eq!(
            existing_subdir(install.path(), "data"),
            None,
            "a file is not a folder"
        );
        assert_eq!(existing_subdir(install.path(), "missing"), None);
        assert_eq!(
            existing_subdir(Path::new(""), "src"),
            None,
            "an unset directory never resolves against the working directory"
        );
    }

    #[test]
    fn saved_maximized_reads_only_the_window_flag() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        assert!(!saved_maximized(dir.path()), "no config opens a normal window");
        for (json, expected) in [
            ("{}", false),
            (r#"{"window":{}}"#, false),
            (r#"{"window":{"maximized":false}}"#, false),
            (r#"{"window":{"maximized":true}}"#, true),
            ("\u{feff}{\"window\":{\"maximized\":true}}", true),
            // Other fields, even ones Config::load would fix, are left to Config::load.
            (r#"{"language":"unknown","launch":{"rt":"off"},"window":{"maximized":true}}"#, true),
            (r#"{"window":{"maximized":"yes"}}"#, false),
            ("not json", false),
        ] {
            fs::write(&path, json).unwrap();
            assert_eq!(saved_maximized(dir.path()), expected, "{json}");
            assert_eq!(fs::read_to_string(&path).unwrap(), json, "the file is never rewritten");
        }
    }

    #[test]
    fn save_window_state_changes_only_the_flag_of_the_file_as_it_is_now() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        // What another launcher saved after this one started: only the file counts.
        let mut config = Config {
            language: "de".into(),
            ..Config::default()
        };
        config.launch.console = "series-x".into();
        config.launch.play_after_shaders = true;
        config.launch.custom_env = vec!["# overlay".into(), "DXVK_HUD=fps".into()];
        config.theme.preset = "paper".into();
        config.save(dir.path()).unwrap();
        save_window_state(dir.path(), true).unwrap();
        config.window.maximized = true;
        assert_eq!(Config::load(dir.path()).unwrap(), config);
        save_window_state(dir.path(), false).unwrap();
        config.window.maximized = false;
        assert_eq!(Config::load(dir.path()).unwrap(), config);

        // A byte order mark is read like Config::load reads it. Nothing is migrated: the
        // legacy ray tracing value stays for Config::load to fix.
        fs::write(&path, "\u{feff}{\"language\":\"fr\",\"launch\":{\"rt\":\"off\"}}").unwrap();
        save_window_state(dir.path(), true).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["window"], serde_json::json!({ "maximized": true }));
        assert_eq!(saved["language"], "fr");
        assert_eq!(saved["launch"]["rt"], "off");

        // The same flag again leaves the file as it is.
        let json = r#"{"language":"it","window":{"maximized":true}}"#;
        fs::write(&path, json).unwrap();
        save_window_state(dir.path(), true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), json);
    }

    #[test]
    fn save_window_state_creates_a_missing_file_from_the_first_run_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        save_window_state(dir.path(), false).unwrap();
        assert!(!path.exists(), "a normal window is the default and needs no file");
        save_window_state(dir.path(), true).unwrap();
        let mut expected = Config::initial(dir.path());
        expected.window.maximized = true;
        assert_eq!(Config::load(dir.path()).unwrap(), expected);
        assert!(saved_maximized(dir.path()));
    }

    #[test]
    fn save_window_state_leaves_an_unreadable_or_invalid_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        for json in [
            "not json",
            r#"{"language":5,"window":{"maximized":false}}"#,
            r#"{"window":{"maximized":"no"}}"#,
            // Valid JSON that Config::validate rejects, some of which Config::load would fix.
            r#"{"launch":{"console":"ps5"}}"#,
            r#"{"language":"xx"}"#,
            r#"{"launch":{"subrenderWorkers":3}}"#,
            r#"{"launch":{"customEnv":["LARP_LOG=trace"]}}"#,
            r#"{"theme":{"preset":"neon"}}"#,
        ] {
            fs::write(&path, json).unwrap();
            save_window_state(dir.path(), true).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), json, "{json}");
        }
    }

    #[test]
    fn old_configs_load_without_window_autoplay_or_environment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(&path, r#"{"language":"de","launch":{"console":"series-x","prepareMode":"fast"}}"#).unwrap();
        let mut config = Config::load(dir.path()).unwrap();
        assert!(!config.window.maximized);
        assert!(!config.launch.play_after_shaders);
        assert!(config.launch.custom_env.is_empty());
        assert_eq!(config.launch.prepare_mode, "fast");
        config.validate().unwrap();
        config.window.maximized = true;
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["window"], serde_json::json!({ "maximized": true }));
        assert_eq!(saved["launch"]["playAfterShaders"], false);
        assert_eq!(saved["launch"]["customEnv"], serde_json::json!([]));
        assert!(saved_maximized(dir.path()));
        assert_eq!(Config::load(dir.path()).unwrap(), config);
    }

    #[test]
    fn custom_env_keeps_order_skips_comments_and_rejects_bad_lines() {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let accepted = lines("# overlay\n\n  DXVK_HUD = fps,frametimes \n_PRIVATE=\nLARP_RT=off\nPATH_EXTRA=C:\\Tools;D:\\a=b");
        assert_eq!(
            custom_env(&accepted).unwrap(),
            [
                ("DXVK_HUD", "fps,frametimes"),
                ("_PRIVATE", ""),
                ("LARP_RT", "off"),
                ("PATH_EXTRA", "C:\\Tools;D:\\a=b"),
            ]
        );
        assert!(custom_env(&[]).unwrap().is_empty());
        // The same lines as the frontend's tests, with the line each problem is reported on.
        for (text, problem) in [
            ("FOO", "line 1: use KEY=VALUE"),
            ("# fine\n=value", "line 2: use KEY=VALUE"),
            ("1ST=x", "line 1: 1ST is not a valid name"),
            ("MY VAR=x", "line 1: MY VAR is not a valid name"),
            ("FÖÖ=x", "line 1: FÖÖ is not a valid name"),
            ("NUL=a\0b", "line 1: values cannot contain NUL characters"),
            ("larp_log=debug", "line 1: larp_log cannot be changed"),
            ("NO_COLOR=0", "line 1: NO_COLOR cannot be changed"),
            ("# fine\nlarp_data_dir=x", "line 2: larp_data_dir comes from the launcher's"),
            ("Foo=1\nBAR=2\nFOO=3", "line 3: FOO is set more than once"),
        ] {
            let error = custom_env(&lines(text)).unwrap_err().to_string();
            assert!(error.starts_with("Environment variables, line "), "{error}");
            assert!(error.contains(problem), "{text:?}: {error}");
        }
        // The folders and files the launcher sets from its own settings, in any case.
        for key in PATH_ENV_KEYS {
            for name in [key.to_string(), key.to_ascii_lowercase()] {
                let error = custom_env(&[format!("{name}=C:\\Other")]).unwrap_err().to_string();
                let expected = format!("line 1: {name} comes from the launcher's own settings");
                assert!(error.contains(&expected), "{error}");
            }
        }
        // A saved line with a line break inside, which the text box would show as two lines,
        // comments included. Line breaks around a line are whitespace, as in the frontend.
        for line in ["FOO=a\rb", "FOO=a\nb", "FOO=1\r\nBAR=2", "# note\nFOO=1", "\n# x\rFOO=1\n"] {
            let error = custom_env(&["DXVK_HUD=fps".into(), line.into()]).unwrap_err().to_string();
            assert!(error.contains("line 2: use one KEY=VALUE per line"), "{line:?}: {error}");
        }
        assert_eq!(
            custom_env(&["\r\nFOO=1\r\n".into(), "\n# note\n".into()]).unwrap(),
            [("FOO", "1")]
        );
    }

    #[test]
    fn custom_env_round_trips_comments_and_blocks_invalid_saves() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.launch.play_after_shaders = true;
        config.launch.custom_env = vec!["# overlay".into(), String::new(), "DXVK_HUD=fps".into()];
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.path().join("launcher-config.json")).unwrap()).unwrap();
        assert_eq!(saved["launch"]["customEnv"], serde_json::json!(["# overlay", "", "DXVK_HUD=fps"]));
        assert_eq!(saved["launch"]["playAfterShaders"], true);
        assert_eq!(Config::load(dir.path()).unwrap(), config);
        config.launch.custom_env.push("dxvk_hud=full".into());
        assert!(config.save(dir.path()).is_err());
        assert_eq!(Config::load(dir.path()).unwrap().launch.custom_env.len(), 3);
    }

    #[test]
    fn load_comments_out_environment_lines_that_would_block_every_save() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("launcher-config.json"),
            r##"{"launch":{"customEnv":["DXVK_HUD=fps","LARP_LOG=trace","dxvk_hud=full","oops","# note"]}}"##,
        )
        .unwrap();
        let config = Config::load(dir.path()).unwrap();
        assert_eq!(
            config.launch.custom_env,
            ["DXVK_HUD=fps", "# LARP_LOG=trace", "# dxvk_hud=full", "# oops", "# note"]
        );
        assert_eq!(custom_env(&config.launch.custom_env).unwrap(), [("DXVK_HUD", "fps")]);
        config.validate().unwrap();
        // The fixed list was saved, so loading again changes nothing.
        assert_eq!(Config::load(dir.path()).unwrap(), config);
    }

    #[test]
    fn load_splits_hand_edited_lines_at_line_breaks_before_checking_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(
            &path,
            r##"{"launch":{"customEnv":["DXVK_HUD=fps\nLARP_DATA_DIR=D:\\Other","# note\r\nFOO=1","BAR=2\rBAZ=3","QUX=4\n"]}}"##,
        )
        .unwrap();
        let config = Config::load(dir.path()).unwrap();
        // Each part is the line the text box shows, checked on its own: the hidden variable
        // after the comment runs, and the data folder is commented out.
        assert_eq!(
            config.launch.custom_env,
            [
                "DXVK_HUD=fps",
                "# LARP_DATA_DIR=D:\\Other",
                "# note",
                "FOO=1",
                "BAR=2",
                "BAZ=3",
                "QUX=4",
                "",
            ]
        );
        assert_eq!(
            custom_env(&config.launch.custom_env).unwrap(),
            [("DXVK_HUD", "fps"), ("FOO", "1"), ("BAR", "2"), ("BAZ", "3"), ("QUX", "4")]
        );
        config.validate().unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["customEnv"], serde_json::json!(config.launch.custom_env));
        assert_eq!(Config::load(dir.path()).unwrap(), config);
    }

    #[test]
    fn discord_rpc_defaults_to_enabled_for_legacy_configs_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(&path, r#"{"launch":{"console":"series-x"}}"#).unwrap();
        let mut config = Config::load(dir.path()).unwrap();
        assert!(config.launch.discord_rpc);

        config.launch.discord_rpc = false;
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["discordRpc"], false);
        assert_eq!(Config::load(dir.path()).unwrap(), config);
    }

    #[test]
    fn monitor_overlay_and_photo_export_default_for_legacy_configs_and_validate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(&path, r#"{"launch":{"console":"series-x"}}"#).unwrap();
        let mut config = Config::load(dir.path()).unwrap();
        assert_eq!(config.launch.monitor, "auto");
        assert_eq!(config.launch.perf_overlay_pos, "top-left");
        assert_eq!(config.launch.perf_overlay_opacity, 85);
        assert!(config.launch.photo_export);

        for pos in SUPPORTED_OVERLAY_POSITIONS {
            config.launch.perf_overlay_pos = (*pos).into();
            config.validate().unwrap();
        }
        config.launch.monitor = r"\\.\DISPLAY2".into();
        config.launch.perf_overlay_pos = "bottom-right".into();
        config.launch.perf_overlay_opacity = 60;
        config.launch.photo_export = false;
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["monitor"], r"\\.\DISPLAY2");
        assert_eq!(saved["launch"]["perfOverlayPos"], "bottom-right");
        assert_eq!(saved["launch"]["perfOverlayOpacity"], 60);
        assert_eq!(saved["launch"]["photoExport"], false);
        assert_eq!(Config::load(dir.path()).unwrap(), config);

        // Validation rejects out-of-range / invalid values.
        for bad_opacity in [0u8, 24, 101, 255] {
            let mut bad = config.clone();
            bad.launch.perf_overlay_opacity = bad_opacity;
            assert!(bad.validate().is_err(), "{bad_opacity}");
        }
        let mut bad_pos = config.clone();
        bad_pos.launch.perf_overlay_pos = "center".into();
        assert!(bad_pos.validate().is_err());

        let mut bad_mon = config.clone();
        bad_mon.launch.monitor = "bad\nmonitor".into();
        assert!(bad_mon.validate().is_err());

        // Hand-edited out-of-range values are normalized cleanly on load.
        fs::write(
            &path,
            r#"{"launch":{"monitor":"  ","perfOverlayPos":"TOP-RIGHT","perfOverlayOpacity":10}}"#,
        )
        .unwrap();
        let repaired = Config::load(dir.path()).unwrap();
        assert_eq!(repaired.launch.monitor, "auto");
        assert_eq!(repaired.launch.perf_overlay_pos, "top-right");
        assert_eq!(repaired.launch.perf_overlay_opacity, 25);
        repaired.validate().unwrap();

        fs::write(
            &path,
            r#"{"launch":{"perfOverlayPos":"invalid","perfOverlayOpacity":200}}"#,
        )
        .unwrap();
        let repaired2 = Config::load(dir.path()).unwrap();
        assert_eq!(repaired2.launch.perf_overlay_pos, "top-left");
        assert_eq!(repaired2.launch.perf_overlay_opacity, 100);
    }

    #[test]
    fn old_sync_switches_never_opt_into_tearing_or_replace_an_ini_choice() {
        for (vsync, existing, expected) in [
            (false, "", None),
            (true, "", Some("vsync")),
            (true, "display_sync = vrr\n", Some("vrr")),
            (true, "display_sync = default\n", None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let path = root.join("launcher-config.json");
            let json = serde_json::json!({
                "paths": { "dataDir": root },
                "launch": { "allowTearing": true, "vsync": vsync }
            });
            fs::write(&path, json.to_string()).unwrap();
            let ini = format!("[picture]\nframe_rate = 30\nhdr = default\n{existing}");
            settings::atomic_write(&settings::path(root), ini.as_bytes()).unwrap();
            let loaded = Config::load(root).unwrap();
            assert_eq!(loaded.launch.legacy_vsync, None);
            let values = settings::load(root).unwrap();
            assert_eq!(values.get("display_sync").map(String::as_str), expected);
            assert_eq!(values["frame_rate"], "30");
            let ini = fs::read_to_string(settings::path(root)).unwrap();
            assert!(ini.contains("hdr = default"));
            assert_eq!(ini.matches("[picture]").count(), 1);
            assert!(!fs::read_to_string(&path).unwrap().contains("allowTearing"));
        }
    }

    #[test]
    fn automatic_mip_bias_preserves_the_saved_manual_offset() {
        let mut config: Config = serde_json::from_str(r#"{"launch":{"mipBias":-0.5}}"#).unwrap();
        assert!(!config.launch.auto_mip_bias);
        for enabled in [true, false] {
            config.launch.auto_mip_bias = enabled;
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["autoMipBias"], enabled);
            config = serde_json::from_value(saved).unwrap();
            assert_eq!(config.launch.auto_mip_bias, enabled);
            assert_eq!(config.launch.mip_bias, Some(-0.5));
        }
    }

    #[test]
    fn anisotropy_round_trips_supported_levels_independently_of_mip_bias() {
        let mut config: Config = serde_json::from_str(r#"{"launch":{"mipBias":-0.5}}"#).unwrap();
        assert_eq!(config.launch.anisotropy, DEFAULT);
        for value in ["2", "4", "8", "16", DEFAULT] {
            config.launch.anisotropy = value.into();
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["anisotropy"], value);
            let restored = serde_json::from_value::<Config>(saved).unwrap();
            assert_eq!(restored.launch.anisotropy, value);
            assert_eq!(restored.launch.mip_bias, Some(-0.5));
        }
        for invalid in ["", "0", "1", "3", "8x", "32"] {
            config.launch.anisotropy = invalid.into();
            assert!(config.validate().is_err(), "{invalid}");
        }
    }

    #[test]
    fn frame_generation_ui_defaults_off_and_round_trips() {
        let mut config: Config = serde_json::from_str(r#"{"launch":{}}"#).unwrap();
        assert!(!config.launch.frame_generation_ui);
        config.launch.frame_generation_ui = true;
        config.validate().unwrap();
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["launch"]["frameGenerationUi"], true);
        let restored: Config = serde_json::from_value(saved).unwrap();
        assert!(restored.launch.frame_generation_ui);
    }

    #[test]
    fn achievement_sound_defaults_enabled_and_active_graphics_profile_validates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(&path, r#"{"launch":{"console":"series-s"}}"#).unwrap();
        let mut config = Config::load(dir.path()).unwrap();
        assert!(config.launch.achievement_sound);
        assert_eq!(config.launch.active_graphics_profile, None);

        config.launch.achievement_sound = false;
        config.launch.active_graphics_profile = Some("8gb-smooth".into());
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["achievementSound"], false);
        assert_eq!(saved["launch"]["activeGraphicsProfile"], "8gb-smooth");
        assert_eq!(Config::load(dir.path()).unwrap(), config);

        let mut bad_ctrl = config.clone();
        bad_ctrl.launch.active_graphics_profile = Some("bad\nprofile".into());
        assert!(bad_ctrl.validate().is_err());

        let mut bad_len = config.clone();
        bad_len.launch.active_graphics_profile = Some("x".repeat(129));
        assert!(bad_len.validate().is_err());
    }

    #[test]
    fn coop_options_default_cleanly_round_trip_and_validate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        fs::write(&path, r#"{"launch":{"console":"series-x"}}"#).unwrap();
        let mut config = Config::load(dir.path()).unwrap();
        assert_eq!(config.launch.coop_mode, "off");
        assert_eq!(config.launch.coop_addr, "127.0.0.1");
        assert_eq!(config.launch.coop_port, DEFAULT_COOP_PORT);
        assert_eq!(config.launch.coop_name, "");
        assert!(config.launch.coop_sync_world);
        assert!(config.launch.coop_hud);

        config.launch.coop_mode = "join".into();
        config.launch.coop_addr = "192.168.1.42".into();
        config.launch.coop_port = 27061;
        config.launch.coop_name = "Lucia".into();
        config.launch.coop_sync_world = false;
        config.launch.coop_hud = false;
        config.save(dir.path()).unwrap();

        let reloaded = Config::load(dir.path()).unwrap();
        assert_eq!(reloaded, config);

        let mut bad_mode = config.clone();
        bad_mode.launch.coop_mode = "invalid".into();
        assert!(bad_mode.validate().is_err());

        let mut bad_port = config.clone();
        bad_port.launch.coop_port = 0;
        assert!(bad_port.validate().is_err());

        let mut bad_name = config.clone();
        bad_name.launch.coop_name = "x".repeat(25);
        assert!(bad_name.validate().is_err());
    }

    #[test]
    fn perf_overlay_loc_defaults_without_rewriting_validates_and_normalizes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        let legacy = r#"{"launch":{"console":"series-x"}}"#;
        fs::write(&path, legacy).unwrap();

        let mut config = Config::load(dir.path()).unwrap();
        assert_eq!(config.launch.perf_overlay_loc, "off");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            legacy,
            "loading a legacy config without perfOverlayLoc must not rewrite the file"
        );

        for loc in SUPPORTED_OVERLAY_LOCATIONS {
            config.launch.perf_overlay_loc = (*loc).into();
            config.validate().unwrap();
        }
        config.launch.perf_overlay_loc = "coords".into();
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["perfOverlayLoc"], "coords");
        assert_eq!(Config::load(dir.path()).unwrap(), config);

        let mut invalid = config.clone();
        invalid.launch.perf_overlay_loc = "compass".into();
        assert!(invalid.validate().is_err());

        fs::write(&path, r#"{"launch":{"perfOverlayLoc":"  DISTRICT  "}}"#).unwrap();
        let normalized = Config::load(dir.path()).unwrap();
        assert_eq!(normalized.launch.perf_overlay_loc, "district");

        fs::write(&path, r#"{"launch":{"perfOverlayLoc":"invalid"}}"#).unwrap();
        let fallback = Config::load(dir.path()).unwrap();
        assert_eq!(fallback.launch.perf_overlay_loc, "off");
    }

    #[test]
    fn auto_save_backup_defaults_without_rewriting_validates_and_clamps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        let legacy = r#"{"launch":{"console":"series-x"}}"#;
        fs::write(&path, legacy).unwrap();

        let mut config = Config::load(dir.path()).unwrap();
        assert!(config.launch.auto_save_backup);
        assert_eq!(
            config.launch.auto_save_backup_keep,
            DEFAULT_AUTO_SAVE_BACKUP_KEEP
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            legacy,
            "loading a legacy config without autoSaveBackup must not rewrite the file"
        );

        config.launch.auto_save_backup = false;
        config.launch.auto_save_backup_keep = 8;
        config.save(dir.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["launch"]["autoSaveBackup"], false);
        assert_eq!(saved["launch"]["autoSaveBackupKeep"], 8);
        assert_eq!(Config::load(dir.path()).unwrap(), config);

        for bad_keep in [0u8, 11, 255] {
            let mut bad = config.clone();
            bad.launch.auto_save_backup_keep = bad_keep;
            assert!(bad.validate().is_err(), "{bad_keep}");
        }

        fs::write(&path, r#"{"launch":{"autoSaveBackupKeep":0}}"#).unwrap();
        let clamped_low = Config::load(dir.path()).unwrap();
        assert_eq!(
            clamped_low.launch.auto_save_backup_keep,
            MIN_AUTO_SAVE_BACKUP_KEEP
        );
        clamped_low.validate().unwrap();

        fs::write(&path, r#"{"launch":{"autoSaveBackupKeep":99}}"#).unwrap();
        let clamped_high = Config::load(dir.path()).unwrap();
        assert_eq!(
            clamped_high.launch.auto_save_backup_keep,
            MAX_AUTO_SAVE_BACKUP_KEEP
        );
        clamped_high.validate().unwrap();
    }
}
