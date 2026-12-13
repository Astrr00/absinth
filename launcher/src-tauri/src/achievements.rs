use std::path::Path;

use anyhow::Result;
use serde::Serialize;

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
}
