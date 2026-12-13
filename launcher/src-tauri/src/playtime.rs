//! Total Playtime Tracker (#1510, #1467): atomically records `absinth.exe`
//! play session duration in `<data_dir>\7952987A\playtime.json`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{save_import::TITLE, settings::atomic_write};

/// Sessions shorter than 3 seconds are treated as immediate startup failures
/// and are not counted toward total playtime or session count.
pub const MIN_SESSION_SECS: u64 = 3;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaytimeStats {
    pub total_secs: u64,
    pub session_count: u64,
    pub last_played_at: Option<u64>,
    pub last_session_secs: u64,
}

/// Resolves `<data_dir>\7952987A\playtime.json`, falling back to
/// `<fallback_base>\data\7952987A\playtime.json` when `data_dir` is unset.
pub fn resolve_path(data_dir: &Path, fallback_base: &Path) -> PathBuf {
    let root = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        data_dir.to_path_buf()
    };
    root.join(TITLE).join("playtime.json")
}

pub fn load(path: &Path) -> Result<PlaytimeStats> {
    match fs::read(path) {
        Ok(bytes) => {
            let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
            serde_json::from_slice(json)
                .with_context(|| format!("Reading playtime from {}", path.display()))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PlaytimeStats::default()),
        Err(err) => Err(err).with_context(|| format!("Opening {}", path.display())),
    }
}

pub fn load_for(data_dir: &Path, fallback_base: &Path) -> Result<PlaytimeStats> {
    load(&resolve_path(data_dir, fallback_base))
}

pub fn save(path: &Path, stats: &PlaytimeStats) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(stats)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

/// Adds a completed play session if `elapsed_secs >= MIN_SESSION_SECS` and
/// persists atomically. Returns `Ok(None)` without writing when ignored.
pub fn record_session(
    path: &Path,
    elapsed_secs: u64,
    ended_at: u64,
) -> Result<Option<PlaytimeStats>> {
    if elapsed_secs < MIN_SESSION_SECS {
        return Ok(None);
    }
    let mut stats = load(path)?;
    stats.total_secs = stats.total_secs.saturating_add(elapsed_secs);
    stats.session_count = stats.session_count.saturating_add(1);
    stats.last_played_at = Some(ended_at);
    stats.last_session_secs = elapsed_secs;
    save(path, &stats)?;
    Ok(Some(stats))
}

pub fn record_session_for(
    data_dir: &Path,
    fallback_base: &Path,
    elapsed_secs: u64,
    ended_at: u64,
) -> Result<Option<PlaytimeStats>> {
    record_session(&resolve_path(data_dir, fallback_base), elapsed_secs, ended_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_returns_zeroed_stats_and_fallback_path_uses_launcher_data_dir() {
        let temp = tempfile::tempdir().unwrap();
        let fallback = temp.path().join("launcher");
        let resolved = resolve_path(Path::new(""), &fallback);
        assert_eq!(resolved, fallback.join("data").join(TITLE).join("playtime.json"));

        let explicit = temp.path().join("custom-data");
        assert_eq!(
            resolve_path(&explicit, &fallback),
            explicit.join(TITLE).join("playtime.json")
        );

        let stats = load_for(Path::new(""), &fallback).unwrap();
        assert_eq!(stats, PlaytimeStats::default());
        assert!(!resolved.exists());
    }

    #[test]
    fn ignores_sub_three_second_launch_errors_without_touching_disk() {
        let temp = tempfile::tempdir().unwrap();
        let path = resolve_path(temp.path(), temp.path());
        for short in [0u64, 1, 2] {
            assert_eq!(record_session(&path, short, 1_765_500_000).unwrap(), None);
            assert!(!path.exists(), "short session {short}s must not create playtime.json");
        }
    }

    #[test]
    fn accumulates_multiple_sessions_atomically_and_serializes_camel_case() {
        let temp = tempfile::tempdir().unwrap();
        let path = resolve_path(temp.path(), temp.path());

        let first = record_session(&path, 3, 1_765_500_000).unwrap().unwrap();
        assert_eq!(
            first,
            PlaytimeStats {
                total_secs: 3,
                session_count: 1,
                last_played_at: Some(1_765_500_000),
                last_session_secs: 3,
            }
        );

        // Short error between real sessions preserves previous stats untouched.
        assert_eq!(record_session(&path, 2, 1_765_500_050).unwrap(), None);
        assert_eq!(load(&path).unwrap(), first);

        let second = record_session(&path, 3661, 1_765_505_000).unwrap().unwrap();
        assert_eq!(
            second,
            PlaytimeStats {
                total_secs: 3664,
                session_count: 2,
                last_played_at: Some(1_765_505_000),
                last_session_secs: 3661,
            }
        );
        assert_eq!(load(&path).unwrap(), second);

        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "totalSecs": 3664,
                "sessionCount": 2,
                "lastPlayedAt": 1_765_505_000u64,
                "lastSessionSecs": 3661,
            })
        );
    }

    #[test]
    fn loads_utf8_bom_playtime_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = resolve_path(temp.path(), temp.path());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "\u{feff}{\"totalSecs\":120,\"sessionCount\":3,\"lastPlayedAt\":1700000000,\"lastSessionSecs\":45}",
        )
        .unwrap();
        assert_eq!(
            load(&path).unwrap(),
            PlaytimeStats {
                total_secs: 120,
                session_count: 3,
                last_played_at: Some(1_700_000_000),
                last_session_secs: 45,
            }
        );
    }
}
