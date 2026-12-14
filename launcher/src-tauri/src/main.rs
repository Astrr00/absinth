#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod achievements;
mod bindings;
mod config;
mod coop_net;
mod cpu;
mod graphics_profiles;
mod hardware;
mod mods;
mod pcsetup;
mod photos;
mod playtime;
mod process;
mod runtimes;
mod save_import;
mod save_profiles;
mod session_history;
mod settings;
mod shortcut;
mod updater;
mod vram_check;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use config::{Config, LaunchOptions, validate_path};
use serde::Serialize;
use settings::Values;
use tauri::{AppHandle, Manager, State, WindowEvent, async_runtime};

#[derive(Clone)]
struct Launcher {
    base: PathBuf,
    operations: Arc<Mutex<()>>,
    settings_io: Arc<Mutex<bool>>,
    runner: process::Runner,
    auto_play: Arc<AtomicBool>,
}

type Reply<T> = std::result::Result<T, String>;

fn reply<T>(result: Result<T>) -> Reply<T> {
    result.map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    app_version: String,
    system_language: Option<String>,
    config: Config,
    config_path: PathBuf,
    default_launch: LaunchOptions,
    single_key_actions: &'static [&'static str],
    definitions: Vec<settings::Definition>,
    notice: Option<String>,
    auto_play: bool,
}

fn has_play_flag<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .skip(1)
        .any(|arg| arg.as_ref().eq_ignore_ascii_case(shortcut::QUICK_PLAY_ARG))
}

#[tauri::command]
fn bootstrap(state: State<'_, Launcher>) -> Bootstrap {
    let (config, notice) = startup_config(&state.base);
    Bootstrap {
        app_version: updater::CURRENT_VERSION.to_owned(),
        system_language: config::system_language(),
        config,
        config_path: state.base.join("launcher-config.json"),
        default_launch: LaunchOptions::default(),
        single_key_actions: bindings::SINGLE_KEY_ACTIONS,
        definitions: settings::definitions(),
        notice,
        auto_play: state.auto_play.swap(false, Ordering::SeqCst),
    }
}

/// The saved config, or the first-run defaults and the reason when it does not load.
fn startup_config(base: &Path) -> (Config, Option<String>) {
    match Config::load(base) {
        Ok(config) => (config, None),
        Err(error) => {
            let mut config = Config::initial(base);
            // The window was built from the file's flag (`setup`): the same flag here leaves
            // the frontend no change to save at startup.
            config.window.maximized = config::saved_maximized(base);
            (config, Some(format!("{error:#}")))
        }
    }
}

#[test]
fn a_config_that_does_not_load_keeps_the_window_it_opened_with() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("launcher-config.json");
    for (json, maximized) in [
        (r#"{"language":5,"window":{"maximized":true}}"#, true),
        (r#"{"language":5}"#, false),
    ] {
        fs::write(&path, json).unwrap();
        let (config, notice) = startup_config(temp.path());
        assert!(notice.is_some(), "{json}");
        assert_eq!(config.window.maximized, maximized, "{json}");
        assert_eq!(fs::read_to_string(&path).unwrap(), json, "nothing is saved at startup");
    }
}

// Off the main thread: DXGI and the display modes take a moment to read.
#[tauri::command(async)]
fn hardware_info() -> hardware::Hardware {
    hardware::detect().with_display()
}

/// The primary display alone, read again when the window gets the focus.
#[tauri::command(async)]
fn display_info() -> Option<hardware::DisplayInfo> {
    hardware::primary_display().map(|monitor| monitor.info())
}

/// All active non-mirroring displays, primary first (#810, #261).
#[tauri::command(async)]
fn list_monitors() -> Vec<hardware::MonitorInfo> {
    hardware::list_monitors()
}

/// Best-effort local LAN IPv4 address for the Co-op Host card (no packets sent).
#[tauri::command]
fn coop_local_ip() -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then(|| ip.to_string())
}

/// Pre-launch Co-op UDP reachability / RTT test (runs off the UI thread).
#[tauri::command]
async fn coop_ping_host(addr: String, port: u16) -> coop_net::CoopPingResult {
    async_runtime::spawn_blocking(move || coop_net::ping_host(&addr, port))
        .await
        .unwrap_or_else(|error| coop_net::CoopPingResult::internal_error(error.to_string()))
}

/// One-click inbound Windows Defender Firewall rule helper for Co-op Host mode.
#[tauri::command]
async fn coop_add_firewall_rule(port: u16) -> Reply<coop_net::CoopFirewallResult> {
    async_runtime::spawn_blocking(move || reply(coop_net::add_firewall_rule(port)))
        .await
        .map_err(|error| error.to_string())?
}

/// Pre-Flight VRAM check (#915): live per-process dedicated GPU memory usage.
#[tauri::command]
async fn vram_usage() -> Reply<vram_check::VramUsage> {
    async_runtime::spawn_blocking(|| reply(vram_check::vram_usage()))
        .await
        .map_err(|error| error.to_string())?
}

/// Pre-Flight VRAM check (#915): safely sends `WM_CLOSE` to a non-system app.
#[tauri::command]
async fn close_vram_app(
    pid: u32,
    expected_name: Option<String>,
) -> Reply<vram_check::CloseAppResult> {
    async_runtime::spawn_blocking(move || {
        reply(vram_check::close_vram_app(pid, expected_name.as_deref()))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Total playtime statistics (#1510, #1467).
#[tauri::command]
fn playtime_status(state: State<'_, Launcher>, config: Config) -> Reply<playtime::PlaytimeStats> {
    reply(playtime::load_for(&config.paths.data_dir, &state.base))
}

/// Creates `Absinth (Quick Play).lnk` on the user's Desktop (#77).
#[tauri::command]
async fn create_desktop_shortcut() -> Reply<shortcut::ShortcutResult> {
    async_runtime::spawn_blocking(|| reply(shortcut::create_desktop_shortcut()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn check_path(key: String, path: PathBuf) -> Reply<()> {
    reply(validate_path(&key, &path))
}

// The mutex serializes saves. A transition to frozen waits for the last
// writer, then releases the mutex so a late IPC cannot block the UI thread
// (including CloseRequested) during a download.
fn settings_write(io: &Mutex<bool>) -> Reply<std::sync::MutexGuard<'_, bool>> {
    let frozen = io.lock().unwrap();
    if *frozen {
        return Err("An update is in progress".into());
    }
    Ok(frozen)
}

fn freeze_for_update<T>(io: &Mutex<bool>, update: impl FnOnce() -> Result<T>) -> Result<T> {
    *io.lock().unwrap() = true;
    let result = update();
    // On success the replacement process owns settings from now on.
    if result.is_err() {
        *io.lock().unwrap() = false;
    }
    result
}

#[test]
fn updater_drains_saves_rejects_late_writes_and_reopens_only_on_failure() {
    let io = Mutex::new(false);
    let writer = settings_write(&io).unwrap();
    std::thread::scope(|scope| {
        let child = scope.spawn(|| freeze_for_update(&io, || -> Result<()> {
            assert!(settings_write(&io).is_err());
            anyhow::bail!("simulated update failure")
        }));
        assert!(!child.is_finished());
        drop(writer);
        assert!(child.join().unwrap().is_err());
    });
    assert!(settings_write(&io).is_ok());
    freeze_for_update(&io, || Ok(())).unwrap();
    assert!(settings_write(&io).is_err());
}

#[tauri::command]
fn save_config(state: State<'_, Launcher>, config: Config) -> Reply<()> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config.save(&state.base))
}

/// Saves only the window flag, onto the file as it is now (#1150), never the frontend's copy of
/// the other settings: see [`config::save_window_state`].
#[tauri::command]
fn save_window_state(state: State<'_, Launcher>, maximized: bool) -> Reply<()> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config::save_window_state(&state.base, maximized))
}

#[tauri::command]
fn load_settings(state: State<'_, Launcher>, data_dir: PathBuf) -> Reply<Values> {
    let _lock = state.settings_io.lock().unwrap();
    reply(config::data_dir(&data_dir).and_then(|dir| settings::load(&dir)))
}

#[tauri::command]
fn achievements_status(data_dir: PathBuf) -> Reply<achievements::AchievementsPayload> {
    let resolved = if data_dir.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        config::data_dir(&data_dir).unwrap_or(data_dir)
    };
    reply(achievements::status(&resolved))
}

#[tauri::command]
fn export_achievements(
    state: State<'_, Launcher>,
    data_dir: PathBuf,
    destination: PathBuf,
) -> Reply<()> {
    let _lock = state.settings_io.lock().unwrap();
    reply(achievements::export_to(&state.base, &data_dir, &destination))
}

#[tauri::command]
fn import_achievements(
    state: State<'_, Launcher>,
    data_dir: PathBuf,
    source: PathBuf,
) -> Reply<achievements::AchievementsPayload> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| "Another launcher operation is in progress".to_owned())?;
    let _settings = settings_write(&state.settings_io)?;
    if state.runner.busy() || vram_check::is_game_process_running() {
        return Err("Close Absinth before restoring achievements.".into());
    }
    reply(achievements::import_from(&data_dir, &source))
}

#[tauri::command]
fn save_settings(state: State<'_, Launcher>, data_dir: PathBuf, changes: Values) -> Reply<Values> {
    let _lock = settings_write(&state.settings_io)?;
    reply(config::data_dir(&data_dir).and_then(|dir| settings::save(&dir, &changes)))
}

#[tauri::command]
fn load_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    let _lock = state.settings_io.lock().unwrap();
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::load(&target))
}

#[tauri::command]
fn save_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
    bindings: bindings::Bindings,
) -> Reply<bindings::BindingsPayload> {
    let _lock = settings_write(&state.settings_io)?;
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::save(&target, bindings))
}

#[tauri::command]
fn reset_bindings(
    state: State<'_, Launcher>,
    bindings_path: PathBuf,
    game_dir: PathBuf,
) -> Reply<bindings::BindingsPayload> {
    let _lock = settings_write(&state.settings_io)?;
    let target = bindings::resolve_path(&bindings_path, &game_dir, &state.base);
    reply(bindings::reset(&target))
}

#[tauri::command]
fn start_process(
    app: AppHandle,
    state: State<'_, Launcher>,
    config: Config,
    kind: process::Kind,
    changes: Values,
) -> Reply<()> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| "Runtime installation is in progress".to_owned())?;
    let _settings = state.settings_io.lock().unwrap();
    reply(state.runner.start(app, &state.base, config, kind, changes))
}

#[tauri::command]
fn stop_process(state: State<'_, Launcher>) -> Reply<()> {
    reply(state.runner.stop())
}

#[tauri::command]
async fn runtime_status(larp_exe: PathBuf) -> Reply<Vec<runtimes::Status>> {
    async_runtime::spawn_blocking(move || {
        let root = process::runtime_dir(&larp_exe).ok();
        runtimes::list(root.as_deref())
    })
    .await
    .map_err(|error| error.to_string())
}

fn runtime_operation(
    state: &Launcher,
    exe: &Path,
    action: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<runtimes::Status>> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| anyhow::anyhow!("An installation is already in progress"))?;
    ensure!(
        !state.runner.busy(),
        "Stop the current LARP operation before installing runtimes"
    );
    let root = process::runtime_dir(exe)?;
    action(&root)?;
    Ok(runtimes::list(Some(&root)))
}

#[tauri::command]
async fn install_runtimes(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: Option<String>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &larp_exe, |root| {
            runtimes::install(&app, root, id.as_deref())
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn import_runtime(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    id: String,
    files: Vec<PathBuf>,
) -> Reply<Vec<runtimes::Status>> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply(runtime_operation(&state, &larp_exe, |root| {
            runtimes::import(&app, root, &id, &files)
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn check_update() -> Reply<updater::UpdateInfo> {
    async_runtime::spawn_blocking(|| reply(updater::check()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn previous_releases() -> Reply<Vec<updater::UpdateInfo>> {
    async_runtime::spawn_blocking(|| reply(updater::previous_releases()))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn install_update(
    app: AppHandle,
    state: State<'_, Launcher>,
    larp_exe: PathBuf,
    version: Option<String>,
) -> Reply<updater::UpdateInfo> {
    let state = state.inner().clone();
    async_runtime::spawn_blocking(move || {
        reply((|| {
            let _operation = state
                .operations
                .try_lock()
                .map_err(|_| anyhow::anyhow!("Another installation or update is already in progress"))?;
            ensure!(
                !state.runner.busy(),
                "Stop VODKA before installing an update"
            );
            freeze_for_update(&state.settings_io, || {
                updater::install_and_restart(&app, &state.base, &larp_exe, version.as_deref())
            })
        })())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Community links the launcher may open, plus the driver download and the
/// Windows display settings page for PC Setup. Only these fixed URLs are accepted.
const COMMUNITY_LINKS: &[(&str, &str)] = &[
    ("larpcity-releases", "https://github.com/larpcity/larp/releases"),
    ("nvidia-driver", "https://www.nvidia.com/en-us/geforce/drivers/"),
    ("display-settings", "ms-settings:display-advanced"),
];

/// The folder `vodka.exe` runs from (its runtimes, the MFG ini), or the
/// launcher's own folder when vodka.exe is not chosen yet.
fn runtime_root(state: &Launcher, config: &Config) -> PathBuf {
    process::runtime_dir(&config.paths.larp_exe).unwrap_or_else(|_| state.base.clone())
}

#[tauri::command]
async fn pc_checks(state: State<'_, Launcher>, config: Config, console: String, texture: String) -> Reply<Vec<pcsetup::Check>> {
    let root = runtime_root(&state, &config);
    async_runtime::spawn_blocking(move || pcsetup::run_checks(&config, &root, &console, &texture))
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn pc_fix(state: State<'_, Launcher>, config: Config, id: String) -> Reply<String> {
    let root = runtime_root(&state, &config);
    let result = async_runtime::spawn_blocking(move || pcsetup::apply(&id, &config, &root))
        .await
        .map_err(|error| error.to_string())?;
    reply(result)
}

#[tauri::command]
fn find_saves(data_dir: PathBuf, extra: Option<PathBuf>) -> Vec<pcsetup::SaveSource> {
    pcsetup::find_saves(&data_dir, extra.as_deref())
}

#[tauri::command]
fn import_saves(state: State<'_, Launcher>, source: PathBuf, data_dir: PathBuf) -> Reply<String> {
    // Match start_process's lock order and hold both locks through the swap.
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| "Another launcher operation is in progress".to_owned())?;
    let _settings = state.settings_io.lock().unwrap();
    if state.runner.busy() {
        return Err("Stop the current operation before importing saves.".into());
    }
    reply(save_import::import_saves(&source, &data_dir))
}

// Serialize save-profile mutations with Play, shader prep, save imports, and
// any externally running `absinth.exe` instance (#160).
fn mutate_save_profiles<T>(
    state: &Launcher,
    config: &Config,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Reply<T> {
    let _operation = state
        .operations
        .try_lock()
        .map_err(|_| "Another launcher operation is in progress".to_owned())?;
    let _settings = state.settings_io.lock().unwrap();
    if state.runner.busy() || vram_check::is_game_process_running() {
        return Err("Close Absinth before changing save profiles.".into());
    }
    reply(
        save_profiles::resolve_title_dir(&config.paths.data_dir, &state.base)
            .and_then(|title| action(&title)),
    )
}

#[tauri::command]
fn save_profiles_list(
    state: State<'_, Launcher>,
    config: Config,
) -> Reply<save_profiles::SaveProfilesList> {
    reply(
        save_profiles::resolve_title_dir(&config.paths.data_dir, &state.base)
            .and_then(|title| save_profiles::list(&title)),
    )
}

#[tauri::command]
fn save_profile_create(
    state: State<'_, Launcher>,
    config: Config,
    name: String,
    copy_current: bool,
) -> Reply<save_profiles::SaveProfilesList> {
    mutate_save_profiles(&state, &config, |title| {
        save_profiles::create(title, &name, copy_current)
    })
}

#[tauri::command]
fn save_profile_switch(
    state: State<'_, Launcher>,
    config: Config,
    target_id: String,
) -> Reply<save_profiles::SaveProfilesList> {
    mutate_save_profiles(&state, &config, |title| {
        save_profiles::switch(title, &target_id)
    })
}

#[tauri::command]
fn save_profile_rename(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
    new_name: String,
) -> Reply<save_profiles::SaveProfilesList> {
    mutate_save_profiles(&state, &config, |title| {
        save_profiles::rename(title, &id, &new_name)
    })
}

#[tauri::command]
fn save_profile_delete(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
) -> Reply<save_profiles::SaveProfilesList> {
    mutate_save_profiles(&state, &config, |title| save_profiles::delete(title, &id))
}

#[tauri::command]
fn open_link(name: String) -> Reply<()> {
    reply((|| {
        let url = COMMUNITY_LINKS
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, url)| *url)
            .context("Unknown link")?;
        let explorer = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .context("The Windows folder could not be located")?
            .join("explorer.exe");
        process::command(explorer)
            .arg(url)
            .spawn()
            .context("Opening the link in your browser")?;
        Ok(())
    })())
}

#[tauri::command]
fn list_mods(config: Config) -> mods::ModList {
    mods::list(&config)
}

// Serialize changes with Play, shader preparation, save imports and updates.
fn change_mod<T>(state: &Launcher, change: impl FnOnce() -> Result<T>) -> Reply<T> {
    let _operation = state.operations.try_lock()
        .map_err(|_| "Another launcher operation is in progress".to_owned())?;
    if state.runner.busy() {
        return Err("Stop the current operation before changing mods.".into());
    }
    reply(change())
}

#[tauri::command]
fn check_mods_dir(config: Config, path: PathBuf) -> Reply<PathBuf> {
    reply(mods::validate_extra_dir(&config, &path))
}

#[tauri::command]
fn toggle_mod(state: State<'_, Launcher>, config: Config, path: PathBuf, enabled: bool) -> Reply<PathBuf> {
    change_mod(&state, || mods::set_enabled(&config, &path, enabled))
}

#[tauri::command]
fn toggle_vise(state: State<'_, Launcher>, config: Config, enabled: bool) -> Reply<()> {
    change_mod(&state, || mods::set_vise_enabled(&config, enabled))
}

#[tauri::command]
fn toggle_vise_item(state: State<'_, Launcher>, config: Config, kind: String, name: String, enabled: bool) -> Reply<()> {
    change_mod(&state, || mods::set_vise_item_enabled(&config, &kind, &name, enabled))
}

#[tauri::command]
fn open_mods_folder(config: Config, kind: String) -> Reply<()> {
    reply((|| {
        let dir = mods::open_target(&config, &kind)?;
        open_directory(&dir)
    })())
}

fn open_directory(path: &Path) -> Result<()> {
    let explorer = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .context("The Windows folder could not be located")?
        .join("explorer.exe");
    process::command(explorer)
        .arg(path)
        .spawn()
        .with_context(|| format!("Opening {}", path.display()))?;
    Ok(())
}

#[tauri::command]
fn open_logs(state: State<'_, Launcher>) -> Reply<()> {
    let logs = state.base.join("logs");
    reply(fs::create_dir_all(&logs).context("Creating the logs folder").and_then(|_| open_directory(&logs)))
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PhotosFolderInfo {
    path: PathBuf,
    count: usize,
}

fn is_photo_extension(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("png")
            || ext.eq_ignore_ascii_case("webp")
            || ext.eq_ignore_ascii_case("bmp")
    })
}

fn prepare_photos_folder(data_dir: &Path, fallback_base: &Path) -> Result<PhotosFolderInfo> {
    let title = save_profiles::resolve_title_dir(data_dir, fallback_base)?;
    let photos = title.join("Photos");
    fs::create_dir_all(&photos).context("Creating the Photos folder")?;
    let mut count = 0usize;
    for entry in fs::read_dir(&photos).with_context(|| format!("Reading {}", photos.display()))? {
        let entry = entry?;
        let path = entry.path();
        if fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.is_file() && !save_import::linked(&meta))
            && is_photo_extension(&path)
        {
            count += 1;
        }
    }
    Ok(PhotosFolderInfo {
        path: photos,
        count,
    })
}

#[tauri::command]
fn open_photos_folder(state: State<'_, Launcher>, config: Config) -> Reply<PhotosFolderInfo> {
    reply((|| {
        let info = prepare_photos_folder(&config.paths.data_dir, &state.base)?;
        open_directory(&info.path)?;
        Ok(info)
    })())
}

#[tauri::command]
fn list_photos(state: State<'_, Launcher>, config: Config) -> Reply<photos::PhotosPayload> {
    reply(photos::list(&config.paths.data_dir, &state.base))
}

#[tauri::command]
fn read_photo(
    state: State<'_, Launcher>,
    config: Config,
    file_name: String,
) -> Reply<tauri::ipc::Response> {
    reply(
        photos::read(&config.paths.data_dir, &state.base, &file_name)
            .map(tauri::ipc::Response::new),
    )
}

#[tauri::command]
fn copy_photo(state: State<'_, Launcher>, config: Config, file_name: String) -> Reply<()> {
    reply(photos::copy_to_clipboard(
        &config.paths.data_dir,
        &state.base,
        &file_name,
    ))
}

#[tauri::command]
fn delete_photo(
    state: State<'_, Launcher>,
    config: Config,
    file_name: String,
) -> Reply<photos::PhotosPayload> {
    reply(photos::delete(
        &config.paths.data_dir,
        &state.base,
        &file_name,
    ))
}

#[tauri::command]
fn session_history_list(
    state: State<'_, Launcher>,
    config: Config,
) -> Reply<Vec<session_history::SessionRecord>> {
    reply(session_history::load_for(
        &config.paths.data_dir,
        &state.base,
    ))
}

#[tauri::command]
fn session_history_clear(state: State<'_, Launcher>, config: Config) -> Reply<()> {
    let _lock = settings_write(&state.settings_io)?;
    reply(session_history::clear_for(
        &config.paths.data_dir,
        &state.base,
    ))
}

#[tauri::command]
fn graphics_profiles_list(
    state: State<'_, Launcher>,
    config: Config,
) -> Reply<Vec<graphics_profiles::GraphicsProfile>> {
    reply(graphics_profiles::list(
        &config.paths.data_dir,
        &state.base,
    ))
}

#[tauri::command]
fn graphics_profile_save(
    state: State<'_, Launcher>,
    config: Config,
    name: String,
    settings: Values,
    include_display: bool,
) -> Reply<Vec<graphics_profiles::GraphicsProfile>> {
    let _lock = settings_write(&state.settings_io)?;
    reply(graphics_profiles::save(
        &state.base,
        &config,
        name,
        settings,
        include_display,
    ))
}

#[tauri::command]
fn graphics_profile_apply(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
) -> Reply<graphics_profiles::AppliedGraphicsProfile> {
    let _lock = settings_write(&state.settings_io)?;
    reply(graphics_profiles::apply(&state.base, &config, &id))
}

#[tauri::command]
fn graphics_profile_delete(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
) -> Reply<Vec<graphics_profiles::GraphicsProfile>> {
    let _lock = settings_write(&state.settings_io)?;
    reply(graphics_profiles::delete(&state.base, &config, &id))
}

#[tauri::command]
fn graphics_profile_rename(
    state: State<'_, Launcher>,
    config: Config,
    id: String,
    new_name: String,
) -> Reply<Vec<graphics_profiles::GraphicsProfile>> {
    let _lock = settings_write(&state.settings_io)?;
    reply(graphics_profiles::rename(
        &state.base,
        &config,
        &id,
        new_name,
    ))
}

#[tauri::command]
fn open_cache(path: PathBuf) -> Reply<()> {
    reply((|| {
        validate_path("cacheDir", &path)?;
        ensure!(path.is_dir(), "The cache folder does not exist yet. Prepare shaders first.");
        open_directory(&path)
    })())
}

#[test]
fn prepare_photos_folder_creates_directory_and_counts_only_image_files() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let info = prepare_photos_folder(&data, temp.path()).unwrap();
    let expected = data.join(save_import::TITLE).join("Photos");
    assert_eq!(info.path, expected);
    assert!(expected.is_dir());
    assert_eq!(info.count, 0);

    fs::write(expected.join("shot1.jpg"), b"\xff\xd8\xff").unwrap();
    fs::write(expected.join("shot2.JPEG"), b"\xff\xd8\xff").unwrap();
    fs::write(expected.join("shot3.png"), b"\x89PNG").unwrap();
    fs::write(expected.join("notes.txt"), b"ignore").unwrap();
    fs::create_dir(expected.join("subdir.jpg")).unwrap();

    let after = prepare_photos_folder(&data, temp.path()).unwrap();
    assert_eq!(after.count, 3);

    // Unset data_dir falls back to <base>\data\7952987A\Photos.
    let fallback = prepare_photos_folder(Path::new(""), temp.path()).unwrap();
    assert_eq!(fallback.path, expected);
    assert_eq!(fallback.count, 3);
}

#[test]
fn play_cli_flag_detection_ignores_exe_name_and_matches_play_arg() {
    assert!(!has_play_flag(["absinth-launcher.exe"]));
    assert!(!has_play_flag(["--play"]));
    assert!(!has_play_flag(["absinth-launcher.exe", "--other"]));
    assert!(has_play_flag(["absinth-launcher.exe", "--play"]));
    assert!(has_play_flag(["absinth-launcher.exe", "--PLAY"]));
    assert!(has_play_flag(["absinth-launcher.exe", "--foo", "--play"]));
}

#[test]
fn open_cache_rejects_missing_or_relative_paths_without_creating_them() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("missing");
    assert!(open_cache(missing.clone()).is_err());
    assert!(!missing.exists());
    assert!(open_cache(PathBuf::from(".")).is_err());
}

/// The build's identity (`build.rs`), kept in the executable as
/// `VODKA-BUILD-ID:<id>;` for scripts/build-release.ps1 to check.
#[used]
static BUILD_ID: &str = concat!("VODKA-BUILD-ID:", env!("VODKA_BUILD_ID"), ";");

#[cfg(windows)]
fn window_error_message(error: &str, runtime_available: bool) -> String {
    let mut message = format!("Absinth could not open the launcher window.\n\n{error}");
    if !runtime_available {
        message.push_str(
            "\n\nThe launcher uses Microsoft Edge WebView2 to display its interface. \
             Windows could not detect the runtime. Install or repair the Evergreen WebView2 Runtime, \
             then reopen the launcher.\n\nhttps://developer.microsoft.com/en-us/microsoft-edge/webview2/",
        );
    }
    message
}

#[cfg(windows)]
fn show_window_error(error: &tauri::Error) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};

    let message = window_error_message(&error.to_string(), tauri::webview_version().is_ok());
    // The webview failed to open, so there is no parent window or web UI to show this error.
    unsafe {
        let _ = MessageBoxW(None, &HSTRING::from(message), w!("Absinth Launcher"), MB_OK | MB_ICONERROR);
    }
}

#[cfg(all(test, windows))]
#[test]
fn webview_guidance_only_appears_when_runtime_detection_fails() {
    let missing = window_error_message("window creation failed", false);
    assert!(missing.contains("window creation failed"));
    assert!(missing.contains("Evergreen WebView2 Runtime"));
    let other = window_error_message("access denied", true);
    assert!(other.contains("access denied"));
    assert!(!other.contains("WebView2"));
}

fn main() {
    std::hint::black_box(BUILD_ID);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            updater::cleanup_old_launcher();
            let legacy = Path::new("F:/UserData/larp-launcher");
            let portable = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_owned))
                .filter(|dir| portable_directory(dir));
            let base = if let Some(dir) = portable {
                dir
            } else if use_legacy_directory(legacy, cfg!(debug_assertions)) {
                legacy.to_owned()
            } else {
                app.path().app_config_dir()?
            };
            let webview_data = base.join("webview");
            fs::create_dir_all(&webview_data)?;
            // Read before the window exists, so a maximized window never flashes at its normal size (#1150).
            let maximized = config::saved_maximized(&base);
            let auto_play = has_play_flag(std::env::args_os());
            app.manage(Launcher {
                base,
                operations: Arc::default(),
                settings_io: Arc::default(),
                runner: process::Runner::default(),
                auto_play: Arc::new(AtomicBool::new(auto_play)),
            });
            let window = &app.config().app.windows[0];
            let result = tauri::WebviewWindowBuilder::from_config(app, window)?
                .data_directory(webview_data)
                .maximized(maximized)
                .build();
            #[cfg(windows)]
            if let Err(error) = &result {
                show_window_error(error);
            }
            result?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if !updater::begin_close() {
                    api.prevent_close();
                    return;
                }
                let _ = window.state::<Launcher>().runner.stop();
            }
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            hardware_info,
            display_info,
            list_monitors,
            coop_local_ip,
            coop_ping_host,
            coop_add_firewall_rule,
            vram_usage,
            close_vram_app,
            playtime_status,
            create_desktop_shortcut,
            check_path,
            save_config,
            save_window_state,
            load_settings,
            achievements_status,
            export_achievements,
            import_achievements,
            save_settings,
            load_bindings,
            save_bindings,
            reset_bindings,
            start_process,
            stop_process,
            runtime_status,
            install_runtimes,
            import_runtime,
            check_update,
            previous_releases,
            install_update,
            open_logs,
            open_cache,
            open_photos_folder,
            list_photos,
            read_photo,
            copy_photo,
            delete_photo,
            session_history_list,
            session_history_clear,
            graphics_profiles_list,
            graphics_profile_save,
            graphics_profile_apply,
            graphics_profile_delete,
            graphics_profile_rename,
            list_mods,
            check_mods_dir,
            toggle_mod,
            open_mods_folder,
            toggle_vise,
            toggle_vise_item,
            open_link,
            pc_checks,
            pc_fix,
            find_saves,
            import_saves,
            save_profiles_list,
            save_profile_create,
            save_profile_switch,
            save_profile_rename,
            save_profile_delete,
        ])
        .run(tauri::generate_context!())
        .expect("LARP Launcher failed to start");
}

// Preserve existing installations without selecting a developer-specific drive
// on a new player's PC just because a folder happens to exist there.
fn use_legacy_directory(dir: &Path, debug: bool) -> bool {
    dir.join("launcher-config.json").is_file() || (debug && dir.parent().is_some_and(Path::is_dir))
}

#[test]
fn release_only_reuses_an_existing_legacy_configuration() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("larp-launcher");
    assert!(use_legacy_directory(&old, true));
    assert!(!use_legacy_directory(&old, false));
    fs::create_dir(&old).unwrap();
    assert!(!use_legacy_directory(&old, false));
    fs::write(old.join("launcher-config.json"), b"{}").unwrap();
    assert!(use_legacy_directory(&old, false));
}

fn portable_directory(dir: &Path) -> bool {
    dir.join("launcher-config.json").is_file()
        || dir.join("absinth-portable.txt").is_file()
        || dir.join("vodka-portable.txt").is_file()
}

#[test]
fn portable_mode_accepts_a_marker_or_an_existing_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    assert!(!portable_directory(dir));
    fs::write(dir.join("vodka-portable.txt"), b"").unwrap();
    assert!(portable_directory(dir));
    fs::remove_file(dir.join("vodka-portable.txt")).unwrap();
    let marker = dir.join("absinth-portable.txt");
    fs::write(&marker, b"").unwrap();
    assert!(portable_directory(dir));
    assert!(!dir.join("launcher-config.json").exists());
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(!portable_directory(dir));
    fs::write(dir.join("launcher-config.json"), b"{}").unwrap();
    assert!(portable_directory(dir));
}
