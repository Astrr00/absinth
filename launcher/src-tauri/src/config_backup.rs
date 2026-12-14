use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    bindings,
    config::{self, Config, LaunchOptions, Paths, Theme, WindowState},
    save_import, settings, updater,
};

pub const BUNDLE_SCHEMA_VERSION: u32 = 1;
const MAX_BUNDLE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleLauncherConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Paths>,
    pub launch: LaunchOptions,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default = "default_bundle_language")]
    pub language: String,
    #[serde(default)]
    pub window: WindowState,
}

fn default_bundle_language() -> String {
    "auto".into()
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigBundle {
    pub schema_version: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub exported_at: u64,
    pub launcher_config: BundleLauncherConfig,
    #[serde(default)]
    pub settings_ini: Option<String>,
    #[serde(default)]
    pub bindings_ini: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigBackupSummary {
    pub destination: PathBuf,
    pub included_paths: bool,
    pub included_settings_ini: bool,
    pub included_bindings_ini: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigRestoreResult {
    pub config: Config,
    pub restored_config: bool,
    pub restored_settings_ini: bool,
    pub restored_bindings_ini: bool,
    pub restored_count: usize,
    pub backups_created: usize,
}

fn resolve_data_dir(base: &Path, configured: &Path) -> Result<PathBuf> {
    if configured.as_os_str().is_empty() {
        Ok(base.join("data"))
    } else {
        config::data_dir(configured)
    }
}

fn read_regular_text_if_present(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || save_import::linked(&meta) {
                return Ok(None);
            }
            let text =
                fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?;
            Ok(Some(text))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("Checking {}", path.display())),
    }
}

fn append_bak_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn backup_existing_file(target: &Path) -> Result<bool> {
    match fs::symlink_metadata(target) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && !save_import::linked(&meta),
                "Existing {} is not a regular file",
                target.display()
            );
            let existing =
                fs::read(target).with_context(|| format!("Reading existing {}", target.display()))?;
            let backup_path = append_bak_path(target);
            if let Ok(bak_meta) = fs::symlink_metadata(&backup_path) {
                ensure!(
                    !save_import::linked(&bak_meta) && !bak_meta.is_dir(),
                    "Refusing to overwrite non-regular backup {}",
                    backup_path.display()
                );
            }
            settings::atomic_write(&backup_path, &existing)?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err).with_context(|| format!("Checking {}", target.display())),
    }
}

fn validate_export_destination(destination: &Path) -> Result<()> {
    config::absolute(destination)?;
    ensure!(
        destination
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
        "Export destination must be a .json file"
    );
    ensure!(
        !config::is_in_source_tree(destination),
        "Choose a destination outside the LARP source tree"
    );
    let parent = destination
        .parent()
        .context("Export destination must have a parent folder")?;
    config::writable_dir(parent)?;
    if let Ok(meta) = fs::symlink_metadata(parent) {
        ensure!(
            !save_import::linked(&meta),
            "Refusing to write into a symlink or reparse point folder"
        );
    }
    match fs::symlink_metadata(destination) {
        Ok(meta) => {
            ensure!(
                !save_import::linked(&meta),
                "Refusing to overwrite a symlink or reparse point"
            );
            ensure!(
                !meta.is_dir(),
                "Export destination {} is a directory",
                destination.display()
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("Checking {}", destination.display())),
    }
    Ok(())
}

fn merge_paths(current: &Paths, incoming: Option<&Paths>) -> Paths {
    let mut merged = current.clone();
    let Some(bundle) = incoming else {
        return merged;
    };
    let adopt_if_valid = |key: &str, candidate: &Path, slot: &mut PathBuf| {
        if !candidate.as_os_str().is_empty() && config::validate_path(key, candidate).is_ok() {
            *slot = candidate.to_owned();
        }
    };
    adopt_if_valid("gameDir", &bundle.game_dir, &mut merged.game_dir);
    adopt_if_valid("larpExe", &bundle.larp_exe, &mut merged.larp_exe);
    adopt_if_valid("dataDir", &bundle.data_dir, &mut merged.data_dir);
    adopt_if_valid("cacheDir", &bundle.cache_dir, &mut merged.cache_dir);
    adopt_if_valid("bindings", &bundle.bindings, &mut merged.bindings);
    adopt_if_valid("shaderReplace", &bundle.shader_replace, &mut merged.shader_replace);
    adopt_if_valid("modsDir", &bundle.mods_dir, &mut merged.mods_dir);
    merged
}

pub fn export_config_bundle(
    base: &Path,
    config: &Config,
    include_paths: bool,
    destination: &Path,
) -> Result<ConfigBackupSummary> {
    config.validate()?;
    validate_export_destination(destination)?;

    let data_dir = resolve_data_dir(base, &config.paths.data_dir)?;
    let settings_path = settings::path(&data_dir);
    let settings_ini = read_regular_text_if_present(&settings_path)?;

    let bindings_path = bindings::resolve_path(
        &config.paths.bindings,
        &config.paths.game_dir,
        &data_dir,
        base,
    );
    let bindings_ini = read_regular_text_if_present(&bindings_path)?;

    let exported_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let bundle = ConfigBundle {
        schema_version: BUNDLE_SCHEMA_VERSION,
        app_version: updater::CURRENT_VERSION.to_owned(),
        exported_at,
        launcher_config: BundleLauncherConfig {
            paths: include_paths.then(|| config.paths.clone()),
            launch: config.launch.clone(),
            theme: config.theme.clone(),
            language: config.language.clone(),
            window: config.window,
        },
        settings_ini: settings_ini.clone(),
        bindings_ini: bindings_ini.clone(),
    };

    let mut bytes = serde_json::to_vec_pretty(&bundle)?;
    bytes.push(b'\n');
    settings::atomic_write(destination, &bytes)?;

    Ok(ConfigBackupSummary {
        destination: destination.to_owned(),
        included_paths: include_paths,
        included_settings_ini: settings_ini.is_some(),
        included_bindings_ini: bindings_ini.is_some(),
    })
}

pub fn import_config_bundle(
    base: &Path,
    current: &Config,
    source: &Path,
) -> Result<ConfigRestoreResult> {
    config::absolute(source)?;
    ensure!(
        source
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json")),
        "Backup file must be a .json file"
    );
    let meta = fs::symlink_metadata(source)
        .with_context(|| format!("Opening {}", source.display()))?;
    ensure!(
        meta.is_file() && !save_import::linked(&meta),
        "Refusing to import from a directory, symlink, or reparse point"
    );
    ensure!(
        meta.len() <= MAX_BUNDLE_BYTES,
        "Backup file is too large (limit 4 MiB)"
    );

    let bytes = fs::read(source).with_context(|| format!("Reading {}", source.display()))?;
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = std::str::from_utf8(stripped).context("Backup file is not valid UTF-8")?;
    let bundle: ConfigBundle =
        serde_json::from_str(text).context("Backup file is not a valid Absinth settings bundle")?;

    ensure!(
        bundle.schema_version == BUNDLE_SCHEMA_VERSION,
        "Unsupported settings backup schema version: {}",
        bundle.schema_version
    );

    if let Some(ref ini) = bundle.settings_ini {
        ensure!(!ini.contains('\0'), "Backup settings.ini contains NUL bytes");
    }
    if let Some(ref bind_ini) = bundle.bindings_ini {
        ensure!(
            !bind_ini.contains('\0'),
            "Backup bindings.ini contains NUL bytes"
        );
        bindings::parse(bind_ini).context("Backup contains invalid bindings.ini")?;
    }

    let next_config = Config {
        paths: merge_paths(&current.paths, bundle.launcher_config.paths.as_ref()),
        launch: bundle.launcher_config.launch,
        theme: bundle.launcher_config.theme,
        language: bundle.launcher_config.language,
        window: bundle.launcher_config.window,
    };
    next_config.validate()?;

    let data_dir = resolve_data_dir(base, &next_config.paths.data_dir)?;
    let settings_path = settings::path(&data_dir);
    let bindings_path = bindings::resolve_path(
        &next_config.paths.bindings,
        &next_config.paths.game_dir,
        &data_dir,
        base,
    );

    // Pre-check target directories and symlinks before mutating anything on disk.
    if bundle.settings_ini.is_some() {
        let parent = settings_path
            .parent()
            .context("settings.ini target has no parent directory")?;
        config::writable_dir(parent)?;
        if let Ok(m) = fs::symlink_metadata(&settings_path) {
            ensure!(
                m.is_file() && !save_import::linked(&m),
                "Existing settings.ini is not a regular file"
            );
        }
    }
    if bundle.bindings_ini.is_some() {
        let parent = bindings_path
            .parent()
            .context("bindings.ini target has no parent directory")?;
        config::writable_dir(parent)?;
        if let Ok(m) = fs::symlink_metadata(&bindings_path) {
            ensure!(
                m.is_file() && !save_import::linked(&m),
                "Existing bindings.ini is not a regular file"
            );
        }
    }

    let mut backups_created = 0usize;
    let mut restored_count = 0usize;

    let config_path = base.join("launcher-config.json");
    if backup_existing_file(&config_path)? {
        backups_created += 1;
    }
    next_config.save(base)?;
    restored_count += 1;

    let mut restored_settings_ini = false;
    if let Some(ref ini) = bundle.settings_ini {
        if backup_existing_file(&settings_path)? {
            backups_created += 1;
        }
        settings::atomic_write(&settings_path, ini.as_bytes())?;
        restored_settings_ini = true;
        restored_count += 1;
    }

    let mut restored_bindings_ini = false;
    if let Some(ref bind_ini) = bundle.bindings_ini {
        if backup_existing_file(&bindings_path)? {
            backups_created += 1;
        }
        settings::atomic_write(&bindings_path, bind_ini.as_bytes())?;
        restored_bindings_ini = true;
        restored_count += 1;
    }

    Ok(ConfigRestoreResult {
        config: next_config,
        restored_config: true,
        restored_settings_ini,
        restored_bindings_ini,
        restored_count,
        backups_created,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_valid_env(root: &Path) -> (PathBuf, Config) {
        let base = root.join("base");
        let game = root.join("game");
        let data = root.join("data");
        let cache = root.join("cache");
        let exe = root.join("absinth.exe");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(game.join(config::GAME_EXE), b"game").unwrap();
        fs::write(&exe, b"runner").unwrap();

        let cfg = Config {
            paths: Paths {
                game_dir: game,
                larp_exe: exe,
                data_dir: data,
                cache_dir: cache,
                bindings: PathBuf::new(),
                shader_replace: PathBuf::new(),
                mods_dir: PathBuf::new(),
            },
            ..Default::default()
        };
        (base, cfg)
    }

    #[test]
    fn round_trip_export_and_import_preserves_local_paths_and_creates_bak_files() {
        let temp = tempfile::tempdir().unwrap();
        let (base_a, mut cfg_a) = make_valid_env(&temp.path().join("pc_a"));
        cfg_a.language = "de".into();
        cfg_a.theme.preset = "obsidian".into();
        cfg_a.theme.colors.insert("accent".into(), "#9d4edd".into());
        cfg_a.launch.console = "series-x".into();
        cfg_a.launch.perf_overlay = true;
        cfg_a.launch.perf_overlay_pos = "bottom-right".into();
        cfg_a.launch.perf_overlay_loc = "coords".into();
        cfg_a.window.maximized = true;
        cfg_a.save(&base_a).unwrap();

        let settings_a = "[picture]\nframe_rate = 60\nupscaler = dlss\n";
        settings::atomic_write(&settings::path(&cfg_a.paths.data_dir), settings_a.as_bytes())
            .unwrap();
        let bindings_a = bindings::format_ini(&bindings::Bindings {
            sensitivity: 0.25,
            invert_y: true,
            ..bindings::Bindings::default()
        });
        let bindings_a_path = cfg_a.paths.game_dir.join("bindings.ini");
        fs::write(&bindings_a_path, &bindings_a).unwrap();

        // Export portable bundle (include_paths = false).
        let bundle_path = temp.path().join("absinth-settings-backup.json");
        let summary = export_config_bundle(&base_a, &cfg_a, false, &bundle_path).unwrap();
        assert!(!summary.included_paths);
        assert!(summary.included_settings_ini);
        assert!(summary.included_bindings_ini);
        assert!(bundle_path.is_file());

        // Inspect raw bundle JSON to ensure paths are omitted & schemaVersion == 1.
        let raw: serde_json::Value =
            serde_json::from_slice(&fs::read(&bundle_path).unwrap()).unwrap();
        assert_eq!(raw["schemaVersion"], 1);
        assert_eq!(raw["appVersion"], updater::CURRENT_VERSION);
        assert!(raw["launcherConfig"].get("paths").is_none());

        // Prepare PC B with completely different paths and existing config/settings/bindings.
        let (base_b, mut cfg_b) = make_valid_env(&temp.path().join("pc_b"));
        cfg_b.language = "en".into();
        cfg_b.launch.console = "series-s".into();
        cfg_b.save(&base_b).unwrap();
        let old_settings_b = "[picture]\nframe_rate = 30\n";
        settings::atomic_write(
            &settings::path(&cfg_b.paths.data_dir),
            old_settings_b.as_bytes(),
        )
        .unwrap();
        let old_bindings_b = bindings::format_ini(&bindings::Bindings::default());
        let bindings_b_path = cfg_b.paths.game_dir.join("bindings.ini");
        fs::write(&bindings_b_path, &old_bindings_b).unwrap();

        let restored = import_config_bundle(&base_b, &cfg_b, &bundle_path).unwrap();
        assert!(restored.restored_config);
        assert!(restored.restored_settings_ini);
        assert!(restored.restored_bindings_ini);
        assert_eq!(restored.restored_count, 3);
        assert_eq!(restored.backups_created, 3);

        // Local paths on PC B are preserved verbatim!
        assert_eq!(restored.config.paths, cfg_b.paths);
        // Launch, theme, language, and window are restored from PC A!
        assert_eq!(restored.config.language, "de");
        assert_eq!(restored.config.theme, cfg_a.theme);
        assert_eq!(restored.config.launch, cfg_a.launch);
        assert_eq!(restored.config.window, cfg_a.window);

        // Restored files on disk match PC A.
        assert_eq!(Config::load(&base_b).unwrap(), restored.config);
        assert_eq!(
            fs::read_to_string(settings::path(&cfg_b.paths.data_dir)).unwrap(),
            settings_a
        );
        assert_eq!(fs::read_to_string(&bindings_b_path).unwrap(), bindings_a);

        // All three .bak safety backups exist and hold PC B's previous contents!
        let cfg_bak = base_b.join("launcher-config.json.bak");
        let settings_bak = append_bak_path(&settings::path(&cfg_b.paths.data_dir));
        let bindings_bak = append_bak_path(&bindings_b_path);
        assert!(cfg_bak.is_file());
        assert!(settings_bak.is_file());
        assert!(bindings_bak.is_file());
        assert_eq!(fs::read_to_string(&settings_bak).unwrap(), old_settings_b);
        assert_eq!(fs::read_to_string(&bindings_bak).unwrap(), old_bindings_b);
        let bak_cfg: Config = serde_json::from_slice(&fs::read(&cfg_bak).unwrap()).unwrap();
        assert_eq!(bak_cfg.language, "en");
        assert_eq!(bak_cfg.launch.console, "series-s");
    }

    #[test]
    fn import_with_include_paths_adopts_valid_paths_and_ignores_missing_ones() {
        let temp = tempfile::tempdir().unwrap();
        let (base_a, cfg_a) = make_valid_env(&temp.path().join("pc_a"));
        let (base_b, cfg_b) = make_valid_env(&temp.path().join("pc_b"));

        let bundle_path = temp.path().join("with-paths.json");
        let summary = export_config_bundle(&base_a, &cfg_a, true, &bundle_path).unwrap();
        assert!(summary.included_paths);

        // Both PC A and PC B paths exist on this machine -> valid bundle paths are adopted.
        let restored = import_config_bundle(&base_b, &cfg_b, &bundle_path).unwrap();
        assert_eq!(restored.config.paths.game_dir, cfg_a.paths.game_dir);
        assert_eq!(restored.config.paths.larp_exe, cfg_a.paths.larp_exe);

        // Now tamper the bundle so gameDir points to a non-existent folder -> local gameDir preserved.
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(&bundle_path).unwrap()).unwrap();
        raw["launcherConfig"]["paths"]["gameDir"] =
            serde_json::Value::String(temp.path().join("missing_game").display().to_string());
        fs::write(&bundle_path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

        let restored2 = import_config_bundle(&base_b, &cfg_b, &bundle_path).unwrap();
        assert_eq!(restored2.config.paths.game_dir, cfg_b.paths.game_dir);
        assert_eq!(restored2.config.paths.larp_exe, cfg_a.paths.larp_exe);
    }

    #[test]
    fn import_rejects_invalid_json_wrong_schema_and_invalid_config_without_creating_bak() {
        let temp = tempfile::tempdir().unwrap();
        let (base, cfg) = make_valid_env(temp.path());
        cfg.save(&base).unwrap();
        let orig_cfg_bytes = fs::read(base.join("launcher-config.json")).unwrap();

        let cases = [
            ("broken.json", "not json at all"),
            ("empty.json", "{}"),
            ("achievements.json", r#"{"achievements":[]}"#),
            (
                "wrong-schema.json",
                r#"{"schemaVersion":99,"launcherConfig":{"launch":{}}}"#,
            ),
            (
                "bad-config.json",
                r#"{"schemaVersion":1,"launcherConfig":{"language":"xx-INVALID","launch":{"console":"series-s"}}}"#,
            ),
            (
                "bad-overlay-loc.json",
                r#"{"schemaVersion":1,"launcherConfig":{"language":"en","launch":{"perfOverlayLoc":"moon"}}}"#,
            ),
            (
                "bad-bindings.json",
                r#"{"schemaVersion":1,"launcherConfig":{"language":"en","launch":{}},"bindingsIni":"MoveUp = NotARealKeyToken\n"}"#,
            ),
        ];

        for (name, body) in cases {
            let file = temp.path().join(name);
            fs::write(&file, body).unwrap();
            assert!(
                import_config_bundle(&base, &cfg, &file).is_err(),
                "{name} must be rejected"
            );
        }

        // Neither .bak nor live launcher-config.json should be touched by rejected imports.
        assert!(!base.join("launcher-config.json.bak").exists());
        assert_eq!(
            fs::read(base.join("launcher-config.json")).unwrap(),
            orig_cfg_bytes
        );
    }
}
