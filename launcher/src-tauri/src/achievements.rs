use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::{config, save_import, settings};

#[allow(dead_code)]
#[path = "../../../crates/larp-game/src/achievements.rs"]
mod catalog;

pub use catalog::{ACHIEVEMENTS, AchievementStore, COUNT, TOTAL_GAMERSCORE, file_in_data_dir};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementItem {
    pub index: u8,
    pub xbox_id: u32,
    pub max_progress: u32,
    pub gamerscore: u16,
    pub tier: &'static str,
    pub secret: bool,
    pub title_en: &'static str,
    pub desc_en: &'static str,
    pub title_de: &'static str,
    pub desc_de: &'static str,
    pub progress: u32,
    pub percent: u32,
    pub unlocked: bool,
    pub unlocked_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementsPayload {
    pub unlocked_count: usize,
    pub total_count: usize,
    pub earned_gamerscore: u16,
    pub total_gamerscore: u16,
    pub items: Vec<AchievementItem>,
}

pub fn status(data_dir: &Path) -> Result<AchievementsPayload> {
    let store = if data_dir.as_os_str().is_empty() {
        AchievementStore::default()
    } else {
        let path = file_in_data_dir(data_dir);
        AchievementStore::load_optional(&path).map_err(anyhow::Error::msg)?
    };
    Ok(from_store(&store))
}

pub fn export_to(fallback_base: &Path, data_dir: &Path, destination: &Path) -> Result<()> {
    let resolved_data = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        config::data_dir(data_dir)?
    };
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

    let path = file_in_data_dir(&resolved_data);
    let store = AchievementStore::load_optional(&path).map_err(anyhow::Error::msg)?;
    let json = store.to_json();
    settings::atomic_write(destination, json.as_bytes())
}

pub fn import_from(data_dir: &Path, source: &Path) -> Result<AchievementsPayload> {
    let dir = config::data_dir(data_dir)?;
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

    let bytes = fs::read(source).with_context(|| format!("Reading {}", source.display()))?;
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = std::str::from_utf8(stripped).context("Backup file is not valid UTF-8")?;
    let parsed_value: serde_json::Value =
        serde_json::from_str(text).context("Backup file is not valid JSON")?;
    ensure!(
        parsed_value
            .get("achievements")
            .and_then(|v| v.as_array())
            .is_some(),
        "Backup JSON must contain an \"achievements\" array"
    );

    let mut store = AchievementStore::parse_json(text).map_err(anyhow::Error::msg)?;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    store.ensure_platinum(now_secs);

    let target = file_in_data_dir(&dir);
    match fs::symlink_metadata(&target) {
        Ok(existing_meta) => {
            ensure!(
                existing_meta.is_file() && !save_import::linked(&existing_meta),
                "Existing achievements.json is not a regular file"
            );
            let existing_bytes = fs::read(&target)
                .with_context(|| format!("Reading existing {}", target.display()))?;
            let backup_path = target.with_extension("json.bak");
            settings::atomic_write(&backup_path, &existing_bytes)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("Checking {}", target.display())),
    }

    store
        .save_atomic(&target)
        .map_err(anyhow::Error::msg)?;
    status(&dir)
}

fn from_store(store: &AchievementStore) -> AchievementsPayload {
    let items = ACHIEVEMENTS
        .iter()
        .zip(store.entries.iter())
        .map(|(meta, entry)| AchievementItem {
            index: meta.index,
            xbox_id: meta.xbox_id,
            max_progress: meta.max_progress,
            gamerscore: meta.gamerscore,
            tier: meta.tier.as_str(),
            secret: meta.secret,
            title_en: meta.title_en,
            desc_en: meta.desc_en,
            title_de: meta.title_de,
            desc_de: meta.desc_de,
            progress: entry.progress,
            percent: entry.percent,
            unlocked: entry.unlocked,
            unlocked_at: entry.unlocked_at,
        })
        .collect();
    AchievementsPayload {
        unlocked_count: store.unlocked_count(),
        total_count: COUNT,
        earned_gamerscore: store.earned_gamerscore(),
        total_gamerscore: TOTAL_GAMERSCORE,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_data_dir_returns_full_locked_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let payload = status(temp.path()).unwrap();
        assert_eq!(payload.total_count, 55);
        assert_eq!(payload.unlocked_count, 0);
        assert_eq!(payload.earned_gamerscore, 0);
        assert_eq!(payload.total_gamerscore, 1000);
        assert_eq!(payload.items.len(), 55);
    }

    #[test]
    fn saved_store_populates_gamerscore_and_progress_items() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = AchievementStore::default();
        store.apply_update(2, 1.0, 1.0, 1, 1_765_500_000).unwrap();
        store.apply_update(14, 100.0, 250.0, 250, 1_765_500_100).unwrap();
        store.save_atomic(&file_in_data_dir(temp.path())).unwrap();

        let payload = status(temp.path()).unwrap();
        assert_eq!(payload.unlocked_count, 1);
        assert_eq!(payload.earned_gamerscore, 20);
        assert!(payload.items[2].unlocked);
        assert_eq!(payload.items[2].unlocked_at, Some(1_765_500_000));
        assert_eq!(payload.items[14].progress, 100);
        assert_eq!(payload.items[14].percent, 40);
    }

    #[test]
    fn export_and_import_round_trip_creates_bak_and_rejects_invalid_json() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let mut store = AchievementStore::default();
        store.apply_update(2, 1.0, 1.0, 1, 1_765_500_000).unwrap();
        store.save_atomic(&file_in_data_dir(&data_dir)).unwrap();

        let backup_file = temp.path().join("export-backup.json");
        export_to(temp.path(), &data_dir, &backup_file).unwrap();
        assert!(backup_file.is_file());

        // Overwrite live progress with a different state.
        let mut modified = AchievementStore::default();
        modified.apply_update(3, 1.0, 1.0, 1, 1_765_500_500).unwrap();
        modified.save_atomic(&file_in_data_dir(&data_dir)).unwrap();

        // Reject empty {} or unrelated JSON (e.g. launcher-config.json) without creating .bak or mutating live file.
        let empty_json = temp.path().join("empty.json");
        fs::write(&empty_json, "{}").unwrap();
        assert!(import_from(&data_dir, &empty_json).is_err());

        let config_like = temp.path().join("launcher-config.json");
        fs::write(&config_like, r#"{"language":"en","launch":{"console":"series-s"}}"#).unwrap();
        assert!(import_from(&data_dir, &config_like).is_err());

        let invalid_json = temp.path().join("broken.json");
        fs::write(&invalid_json, "not json").unwrap();
        assert!(import_from(&data_dir, &invalid_json).is_err());

        let bak_path = file_in_data_dir(&data_dir).with_extension("json.bak");
        assert!(!bak_path.exists());
        assert!(status(&data_dir).unwrap().items[3].unlocked);
        assert!(!status(&data_dir).unwrap().items[2].unlocked);

        // Now import the valid backup -> backs up existing to .bak and restores slot 2.
        let restored = import_from(&data_dir, &backup_file).unwrap();
        assert!(restored.items[2].unlocked);
        assert!(!restored.items[3].unlocked);
        assert!(bak_path.is_file());
        let bak_store = AchievementStore::load_optional(&bak_path).unwrap();
        assert!(bak_store.entries[3].unlocked);
    }

    #[cfg(windows)]
    #[test]
    fn export_and_import_reject_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let target = temp.path().join("real.json");
        fs::write(&target, r#"{"achievements":[]}"#).unwrap();
        let link = temp.path().join("link.json");
        if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
            assert!(export_to(temp.path(), &data_dir, &link).is_err());
            assert!(import_from(&data_dir, &link).is_err());
        }
    }
}
