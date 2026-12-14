//! Auto-Save-Backup Engine: rolling timestamped ZIP snapshots of active saves
//! (`<data_dir>/7952987A`) stored under `<data_dir>/auto-backups/autosave-<unix_secs>.zip`.
//!
//! Safety invariants:
//! - Strictly excludes `Photos/`, `settings.ini`, `achievements.json`, `*.bak`,
//!   inactive `profiles/`, and launcher metadata files so backups stay lean and
//!   strictly save-data only.
//! - Rejects symlinks and NTFS reparse points everywhere.
//! - Writes ZIP archives atomically (`.tmp` + `sync_all` + rename).
//! - Validates backup filenames and every ZIP entry against path traversal,
//!   zip bombs, reserved Windows names, and non-save overwrites before mutating
//!   active saves.
//! - Creates a pre-restore safety backup before atomically swapping active saves.

use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{
    config,
    save_import::{TITLE, linked},
    settings::atomic_write,
};

const AUTO_BACKUPS_DIR: &str = "auto-backups";
pub const MIN_AUTO_BACKUPS: usize = 1;
pub const MAX_AUTO_BACKUPS: usize = 10;

const MAX_ARCHIVE_FILES: usize = 10_000;
const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;
const UNIX_SYMLINK_MODE_MASK: u32 = 0o170000;
const UNIX_SYMLINK_MODE_TYPE: u32 = 0o120000;

const EXCLUDED_TOP_LEVEL_DIRS: &[&str] = &["photos", "profiles"];

const EXCLUDED_TOP_LEVEL_FILES: &[&str] = &[
    "settings.ini",
    "achievements.json",
    "profiles.json",
    "playtime.json",
    "session-history.json",
    "session-latest.json",
    "graphics-profiles.json",
    "crashes.log",
];

const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSaveBackupInfo {
    pub file_name: String,
    pub created_at: u64,
    pub size_bytes: u64,
    pub file_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedBackupName {
    created_at: u64,
    seq: u32,
    pre_restore: bool,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Resolves the effective data directory, falling back to `<fallback_base>/data`
/// when `data_dir` is unset.
#[allow(dead_code)]
pub fn resolve_data_dir(data_dir: &Path, fallback_base: &Path) -> Result<PathBuf> {
    if data_dir.as_os_str().is_empty() {
        config::data_dir(&fallback_base.join("data"))
    } else {
        config::data_dir(data_dir)
    }
}

fn backups_dir(resolved_data_dir: &Path) -> PathBuf {
    resolved_data_dir.join(AUTO_BACKUPS_DIR)
}

fn title_dir(resolved_data_dir: &Path) -> PathBuf {
    resolved_data_dir.join(TITLE)
}

fn ensure_not_linked_if_exists(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !linked(&meta),
                "Refusing to access symlink or reparse point: {}",
                path.display()
            );
            Ok(Some(meta))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("Checking {}", path.display())),
    }
}

fn ensure_plain_dir_if_exists(path: &Path) -> Result<bool> {
    match ensure_not_linked_if_exists(path)? {
        Some(meta) => {
            ensure!(
                meta.is_dir(),
                "Expected a regular directory at {}",
                path.display()
            );
            Ok(true)
        }
        None => Ok(false),
    }
}

fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim();
    RESERVED_WINDOWS_NAMES
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
}

fn is_excluded_top_level_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    EXCLUDED_TOP_LEVEL_DIRS.contains(&lower.as_str())
        || lower.starts_with("saves-backup-")
        || lower.starts_with(".tmp")
}

fn is_excluded_top_level_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    EXCLUDED_TOP_LEVEL_FILES.contains(&lower.as_str())
}

fn is_excluded_any_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".bak") || lower.ends_with(".tmp")
}

/// Validates a backup archive filename inside `<data_dir>/auto-backups/`.
pub fn validate_backup_file_name(file_name: &str) -> Result<&str> {
    ensure!(
        !file_name.is_empty() && file_name.len() <= 128 && !file_name.contains('\0'),
        "Invalid backup file name."
    );
    ensure!(
        !file_name.contains('/') && !file_name.contains('\\') && !file_name.contains(".."),
        "Backup file name cannot contain path separators or traversal."
    );
    ensure!(
        file_name.starts_with("autosave-") && file_name.ends_with(".zip"),
        "Backup file name must match autosave-*.zip."
    );
    ensure!(
        file_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.'),
        "Backup file name contains invalid characters."
    );
    let mut components = Path::new(file_name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => bail!("Invalid backup file name."),
    }
    ensure!(
        !is_reserved_windows_name(file_name),
        "Invalid backup file name."
    );
    Ok(file_name)
}

fn parse_backup_name(file_name: &str) -> Option<ParsedBackupName> {
    let stem = file_name
        .strip_prefix("autosave-")?
        .strip_suffix(".zip")?;
    let mut parts = stem.split('-');
    let created_at = parts.next()?.parse::<u64>().ok()?;
    let rest: Vec<&str> = parts.collect();
    match rest.as_slice() {
        [] => Some(ParsedBackupName {
            created_at,
            seq: 1,
            pre_restore: false,
        }),
        [seq_str] => Some(ParsedBackupName {
            created_at,
            seq: seq_str.parse::<u32>().ok()?,
            pre_restore: false,
        }),
        ["pre", "restore"] => Some(ParsedBackupName {
            created_at,
            seq: 1,
            pre_restore: true,
        }),
        ["pre", "restore", seq_str] => Some(ParsedBackupName {
            created_at,
            seq: seq_str.parse::<u32>().ok()?,
            pre_restore: true,
        }),
        _ => None,
    }
}

fn collect_save_files(title_root: &Path) -> Result<Vec<(String, PathBuf)>> {
    if !ensure_plain_dir_if_exists(title_root)? {
        return Ok(Vec::new());
    }
    let mut collected = Vec::new();
    let mut pending: Vec<(PathBuf, Vec<String>)> = vec![(title_root.to_owned(), Vec::new())];
    while let Some((dir, rel_parts)) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("Reading {}", dir.display()))? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("Inspecting {}", path.display()))?;
            let os_name = entry.file_name();
            let Some(name) = os_name.to_str() else {
                continue;
            };
            if rel_parts.is_empty() {
                if meta.is_dir() && !linked(&meta) && is_excluded_top_level_dir(name) {
                    continue;
                }
                if meta.is_file() && !linked(&meta) && is_excluded_top_level_file(name) {
                    continue;
                }
            }
            if meta.is_file() && !linked(&meta) && is_excluded_any_file(name) {
                continue;
            }
            if linked(&meta) || !(meta.is_file() || meta.is_dir()) {
                bail!(
                    "Refusing to back up symlink, reparse point, or special file: {}",
                    path.display()
                );
            }
            let mut next_parts = rel_parts.clone();
            next_parts.push(name.to_owned());
            if meta.is_dir() {
                pending.push((path, next_parts));
            } else {
                collected.push((next_parts.join("/"), path));
            }
        }
    }
    collected.sort();
    Ok(collected)
}

fn allocate_backup_name(dir: &Path, now: u64, pre_restore: bool) -> Result<String> {
    let mut max_seq: Option<u32> = None;
    if ensure_plain_dir_if_exists(dir)? {
        for entry in fs::read_dir(dir).with_context(|| format!("Reading {}", dir.display()))? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if let Some(parsed) = parse_backup_name(&name)
                && parsed.created_at == now
                && parsed.pre_restore == pre_restore
            {
                max_seq = Some(max_seq.map_or(parsed.seq, |cur| cur.max(parsed.seq)));
            }
        }
    }
    let next_seq = max_seq.map_or(1, |m| m.saturating_add(1));
    let candidate = match (pre_restore, next_seq) {
        (false, 1) => format!("autosave-{now}.zip"),
        (false, n) => format!("autosave-{now}-{n}.zip"),
        (true, 1) => format!("autosave-{now}-pre-restore.zip"),
        (true, n) => format!("autosave-{now}-pre-restore-{n}.zip"),
    };
    validate_backup_file_name(&candidate)?;
    Ok(candidate)
}

fn write_backup_zip(
    resolved_data_dir: &Path,
    pre_restore: bool,
) -> Result<Option<AutoSaveBackupInfo>> {
    let title = title_dir(resolved_data_dir);
    let files = collect_save_files(&title)?;
    if files.is_empty() {
        return Ok(None);
    }

    let dir = backups_dir(resolved_data_dir);
    let _ = ensure_plain_dir_if_exists(&dir)?;
    fs::create_dir_all(&dir).with_context(|| format!("Creating {}", dir.display()))?;

    let now = now_secs();
    let file_name = allocate_backup_name(&dir, now, pre_restore)?;
    let final_path = dir.join(&file_name);

    let mut temp = tempfile::Builder::new()
        .prefix(".autosave-")
        .suffix(".tmp")
        .tempfile_in(&dir)
        .with_context(|| format!("Creating temporary backup in {}", dir.display()))?;
    {
        let mut writer = ZipWriter::new(temp.as_file_mut());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (rel_name, src_path) in &files {
            writer
                .start_file(rel_name, options)
                .with_context(|| format!("Adding {rel_name} to save backup"))?;
            let mut src = File::open(src_path)
                .with_context(|| format!("Reading save file {}", src_path.display()))?;
            io::copy(&mut src, &mut writer)
                .with_context(|| format!("Compressing {rel_name} into save backup"))?;
        }
        writer.finish().context("Finalizing save backup ZIP")?;
    }
    temp.as_file().sync_all()?;
    temp.persist(&final_path)
        .with_context(|| format!("Saving {}", final_path.display()))?;

    let size_bytes = fs::metadata(&final_path)
        .with_context(|| format!("Inspecting {}", final_path.display()))?
        .len();

    Ok(Some(AutoSaveBackupInfo {
        file_name,
        created_at: now,
        size_bytes,
        file_count: files.len(),
    }))
}

fn list_sorted_entries(dir: &Path) -> Result<Vec<(ParsedBackupName, AutoSaveBackupInfo)>> {
    if !ensure_plain_dir_if_exists(dir)? {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("Reading {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || linked(&meta) {
            continue;
        }
        let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if validate_backup_file_name(&file_name).is_err() {
            continue;
        }
        let fallback_ts = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let parsed = parse_backup_name(&file_name).unwrap_or(ParsedBackupName {
            created_at: fallback_ts,
            seq: 0,
            pre_restore: false,
        });
        let Some(archive) = File::open(&path)
            .ok()
            .and_then(|f| ZipArchive::new(f).ok())
        else {
            continue;
        };
        let file_count = archive
            .file_names()
            .filter(|name| !name.ends_with('/'))
            .count();
        entries.push((
            parsed.clone(),
            AutoSaveBackupInfo {
                file_name,
                created_at: parsed.created_at,
                size_bytes: meta.len(),
                file_count,
            },
        ));
    }
    entries.sort_by(|(pa, a), (pb, b)| {
        pb.created_at
            .cmp(&pa.created_at)
            .then_with(|| pb.seq.cmp(&pa.seq))
            .then_with(|| pb.pre_restore.cmp(&pa.pre_restore))
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    Ok(entries)
}

/// Creates a rolling timestamped ZIP backup of the active save folder
/// (`<data_dir>/7952987A`) under `<data_dir>/auto-backups/autosave-<unix_secs>.zip`.
///
/// Returns `Ok(None)` if no save files exist yet, and prunes the oldest backups
/// beyond `keep.clamp(1, 10)`.
pub fn create_auto_backup(data_dir: &Path, keep: usize) -> Result<Option<AutoSaveBackupInfo>> {
    let resolved = config::data_dir(data_dir)?;
    let keep = keep.clamp(MIN_AUTO_BACKUPS, MAX_AUTO_BACKUPS);
    let Some(created) = write_backup_zip(&resolved, false)? else {
        return Ok(None);
    };

    let dir = backups_dir(&resolved);
    let existing = list_sorted_entries(&dir)?;
    for (_, info) in existing.into_iter().skip(keep) {
        if info.file_name == created.file_name {
            continue;
        }
        let target = dir.join(&info.file_name);
        if let Ok(Some(meta)) = ensure_not_linked_if_exists(&target)
            && meta.is_file()
        {
            let _ = fs::remove_file(&target);
        }
    }
    Ok(Some(created))
}

/// Lists all auto-save backups under `<data_dir>/auto-backups/`, newest first.
pub fn list_auto_backups(data_dir: &Path) -> Result<Vec<AutoSaveBackupInfo>> {
    let resolved = config::data_dir(data_dir)?;
    let dir = backups_dir(&resolved);
    Ok(list_sorted_entries(&dir)?
        .into_iter()
        .map(|(_, info)| info)
        .collect())
}

fn validate_zip_entry_rel_path(raw_name: &str) -> Result<PathBuf> {
    ensure!(
        !raw_name.is_empty() && !raw_name.contains('\0') && !raw_name.contains('\\'),
        "Backup archive contains an invalid path entry: {raw_name}"
    );
    ensure!(
        !raw_name.starts_with('/'),
        "Backup archive contains an absolute path entry: {raw_name}"
    );
    let mut parts = Vec::new();
    for segment in raw_name.split('/') {
        ensure!(
            !segment.is_empty() && segment != "." && segment != "..",
            "Backup archive contains unsafe path traversal: {raw_name}"
        );
        ensure!(
            !segment
                .chars()
                .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')),
            "Backup archive contains invalid path characters: {raw_name}"
        );
        ensure!(
            !is_reserved_windows_name(segment),
            "Backup archive contains reserved Windows filename: {raw_name}"
        );
        parts.push(segment);
    }
    let first = parts[0];
    if parts.len() > 1 {
        ensure!(
            !is_excluded_top_level_dir(first),
            "Backup archive contains disallowed non-save directory: {raw_name}"
        );
    } else {
        ensure!(
            !is_excluded_top_level_file(first),
            "Backup archive contains disallowed non-save file: {raw_name}"
        );
    }
    let last = *parts.last().unwrap();
    ensure!(
        !is_excluded_any_file(last),
        "Backup archive contains disallowed temporary or backup file: {raw_name}"
    );

    let mut rel = PathBuf::new();
    for part in parts {
        rel.push(part);
    }
    for comp in rel.components() {
        ensure!(
            matches!(comp, Component::Normal(_)),
            "Backup archive contains non-normal path component: {raw_name}"
        );
    }
    Ok(rel)
}

fn install_loose_tree(staged_root: &Path, title_root: &Path) -> Result<()> {
    let mut pending = vec![(staged_root.to_owned(), title_root.to_owned(), true)];
    while let Some((src_dir, dst_dir, is_root)) = pending.pop() {
        for entry in fs::read_dir(&src_dir).with_context(|| format!("Reading {}", src_dir.display()))? {
            let entry = entry?;
            let name = entry.file_name();
            if is_root && name.eq_ignore_ascii_case("saves") {
                continue;
            }
            let src_path = entry.path();
            let dst_path = dst_dir.join(&name);
            let meta = fs::symlink_metadata(&src_path)?;
            if meta.is_dir() {
                let _ = ensure_plain_dir_if_exists(&dst_path)?;
                fs::create_dir_all(&dst_path)?;
                pending.push((src_path, dst_path, false));
            } else {
                if let Some(dst_meta) = ensure_not_linked_if_exists(&dst_path)? {
                    ensure!(
                        dst_meta.is_file(),
                        "Expected regular file at {}",
                        dst_path.display()
                    );
                }
                let bytes = fs::read(&src_path)?;
                atomic_write(&dst_path, &bytes)?;
            }
        }
    }
    Ok(())
}

/// Restores a validated auto-save backup atomically into `<data_dir>/7952987A`.
///
/// Strictly rejects path traversal, creates a safety pre-restore backup of any
/// current saves first, and swaps active saves transactionally on the same
/// volume with rollback on failure. Returns the number of restored files.
pub fn restore_auto_backup(data_dir: &Path, file_name: &str) -> Result<usize> {
    let resolved = config::data_dir(data_dir)?;
    let valid_name = validate_backup_file_name(file_name)?;
    let dir = backups_dir(&resolved);
    ensure!(
        ensure_plain_dir_if_exists(&dir)?,
        "Auto-backups folder does not exist."
    );
    let archive_path = dir.join(valid_name);
    let archive_meta = fs::symlink_metadata(&archive_path)
        .with_context(|| format!("Backup not found: {valid_name}"))?;
    ensure!(
        archive_meta.is_file() && !linked(&archive_meta),
        "Refusing to restore non-regular or linked backup file: {valid_name}"
    );

    let title = title_dir(&resolved);
    let _ = ensure_plain_dir_if_exists(&title)?;
    fs::create_dir_all(&title).with_context(|| format!("Creating {}", title.display()))?;

    let file =
        File::open(&archive_path).with_context(|| format!("Opening {}", archive_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("Reading ZIP archive {}", archive_path.display()))?;

    // Extract into a same-volume staging directory while validating every entry.
    let staging = tempfile::tempdir_in(&title)?;
    let staged_root = staging.path().join("staged");
    fs::create_dir(&staged_root)?;

    let mut restored_files = 0usize;
    let mut total_uncompressed = 0u64;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if let Some(mode) = entry.unix_mode() {
            ensure!(
                (mode & UNIX_SYMLINK_MODE_MASK) != UNIX_SYMLINK_MODE_TYPE,
                "Refusing to extract symlink from backup archive: {}",
                entry.name()
            );
        }
        let raw_name = entry.name().to_owned();
        if entry.is_dir() || raw_name.ends_with('/') {
            let trimmed = raw_name.trim_end_matches('/');
            if !trimmed.is_empty() {
                let _ = validate_zip_entry_rel_path(trimmed)?;
            }
            continue;
        }
        restored_files = restored_files.saturating_add(1);
        ensure!(
            restored_files <= MAX_ARCHIVE_FILES,
            "Backup archive exceeds maximum file count ({MAX_ARCHIVE_FILES})."
        );
        let rel = validate_zip_entry_rel_path(&raw_name)?;
        let declared_size = entry.size();
        ensure!(
            total_uncompressed.saturating_add(declared_size) <= MAX_ARCHIVE_UNCOMPRESSED_BYTES,
            "Backup archive exceeds maximum uncompressed size."
        );

        let dst = staged_root.join(&rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create_new(&dst)
            .with_context(|| format!("Staging restored file {}", dst.display()))?;
        let remaining = MAX_ARCHIVE_UNCOMPRESSED_BYTES.saturating_sub(total_uncompressed);
        let written = io::copy(&mut entry.by_ref().take(remaining + 1), &mut out)
            .with_context(|| format!("Extracting {raw_name}"))?;
        ensure!(
            written <= remaining,
            "Backup archive exceeds maximum uncompressed size."
        );
        out.sync_all()?;
        total_uncompressed = total_uncompressed.saturating_add(written);
    }

    ensure!(restored_files > 0, "Backup archive contains no save files.");

    // Always capture a pre-restore safety snapshot of current saves before mutating live saves.
    let _ = write_backup_zip(&resolved, true)
        .context("Creating pre-restore safety backup before restoring saves")?;

    // Atomically swap `<title_dir>/saves` when present in the archive, with full rollback on error.
    let staged_saves = staged_root.join("saves");
    if staged_saves.is_dir() {
        let live_saves = title.join("saves");
        let had_live = ensure_plain_dir_if_exists(&live_saves)?;
        let parked_old = staging.path().join("old_saves");
        if had_live {
            fs::rename(&live_saves, &parked_old)
                .with_context(|| format!("Moving current saves {}", live_saves.display()))?;
        }
        if let Err(err) = fs::rename(&staged_saves, &live_saves) {
            if had_live {
                let _ = fs::rename(&parked_old, &live_saves);
            }
            return Err(err).context("Installing restored saves");
        }
    }

    // Install any non-`saves/` top-level save files atomically without touching excluded files.
    install_loose_tree(&staged_root, &title)?;

    Ok(restored_files)
}

/// Deletes a single validated auto-save backup file from `<data_dir>/auto-backups/`.
pub fn delete_auto_backup(data_dir: &Path, file_name: &str) -> Result<()> {
    let resolved = config::data_dir(data_dir)?;
    let valid_name = validate_backup_file_name(file_name)?;
    let dir = backups_dir(&resolved);
    ensure!(
        ensure_plain_dir_if_exists(&dir)?,
        "Auto-backups folder does not exist."
    );
    let target = dir.join(valid_name);
    let meta = fs::symlink_metadata(&target)
        .with_context(|| format!("Backup not found: {valid_name}"))?;
    ensure!(
        meta.is_file() && !linked(&meta),
        "Refusing to delete non-regular or linked backup file: {valid_name}"
    );
    fs::remove_file(&target).with_context(|| format!("Deleting {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_file(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn write_save_slot(data_dir: &Path, slot: &str, version: &str, payload: &[u8]) {
        let dir = data_dir
            .join(TITLE)
            .join("saves")
            .join("0009000000000001")
            .join("default")
            .join(format!("{slot}~0123456789abcdef"))
            .join(version);
        write_file(&dir.join("manifest"), b"manifest-data");
        write_file(&dir.join("0"), payload);
    }

    #[test]
    fn empty_or_excluded_only_dir_returns_none_without_creating_auto_backups() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        fs::create_dir_all(&data).unwrap();

        // Completely empty data_dir.
        assert_eq!(create_auto_backup(&data, 5).unwrap(), None);
        assert!(list_auto_backups(&data).unwrap().is_empty());
        assert!(!backups_dir(&data).exists());

        // Only excluded files exist under 7952987A.
        let title = data.join(TITLE);
        write_file(&title.join("Photos/shot.jpg"), b"jpeg-bytes");
        write_file(&title.join("settings.ini"), b"[picture]\nframe_rate = 60\n");
        write_file(&title.join("achievements.json"), b"{\"items\":[]}");
        write_file(&title.join("settings.ini.bak"), b"old-settings");
        write_file(&title.join("saves/slot.bak"), b"ignored-bak");
        write_file(&title.join("profiles/alt/saves/0"), b"inactive-profile");
        write_file(&title.join("session-history.json"), b"[]");

        assert_eq!(create_auto_backup(&data, 5).unwrap(), None);
        assert!(!backups_dir(&data).exists());
    }

    #[test]
    fn create_auto_backup_selects_strictly_save_files_and_serializes_camel_case() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let title = data.join(TITLE);

        write_save_slot(&data, "SARC0001", "v1", b"story-progress-v1");
        write_file(&title.join("Photos/beach.jpg"), b"big-photo");
        write_file(&title.join("settings.ini"), b"[picture]\n");
        write_file(&title.join("achievements.json"), b"{}");
        write_file(&title.join("saves/temp.bak"), b"ignore-me");
        write_file(&title.join("profiles/speedrun/0"), b"inactive-profile");

        let info = create_auto_backup(&data, 5).unwrap().unwrap();
        assert!(info.file_name.starts_with("autosave-"));
        assert!(info.file_name.ends_with(".zip"));
        assert!(info.created_at > 0);
        assert!(info.size_bytes > 0);
        assert_eq!(info.file_count, 2); // manifest + 0

        // Verify JSON contract (camelCase).
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["fileName"], info.file_name);
        assert_eq!(json["createdAt"], info.created_at);
        assert_eq!(json["sizeBytes"], info.size_bytes);
        assert_eq!(json["fileCount"], 2);

        // Verify ZIP contents strictly exclude Photos, settings.ini, achievements.json, *.bak, profiles.
        let zip_path = backups_dir(&data).join(&info.file_name);
        let archive = ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let names: Vec<String> = archive.file_names().map(str::to_owned).collect();
        assert_eq!(names.len(), 2);
        assert!(names.iter().all(|n| n.starts_with("saves/")));
        assert!(!names.iter().any(|n| n.contains("Photos")));
        assert!(!names.iter().any(|n| n.contains("settings.ini")));
        assert!(!names.iter().any(|n| n.contains("achievements.json")));
        assert!(!names.iter().any(|n| n.ends_with(".bak")));
        assert!(!names.iter().any(|n| n.contains("profiles/")));
    }

    #[test]
    fn rolling_pruning_clamps_keep_and_orders_newest_first() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        write_save_slot(&data, "SARC0001", "v1", b"save-a");

        // keep = 0 clamps to 1.
        let b1 = create_auto_backup(&data, 0).unwrap().unwrap();
        let b2 = create_auto_backup(&data, 0).unwrap().unwrap();
        assert_ne!(b1.file_name, b2.file_name);
        let listed_one = list_auto_backups(&data).unwrap();
        assert_eq!(listed_one.len(), 1);
        assert_eq!(listed_one[0].file_name, b2.file_name);

        // Create 5 backups with keep = 3 -> retains only the 3 newest, newest first.
        let mut names = Vec::new();
        for i in 0..5 {
            write_save_slot(&data, "SARC0001", "v1", format!("save-{i}").as_bytes());
            let created = create_auto_backup(&data, 3).unwrap().unwrap();
            names.push(created.file_name);
        }
        let listed = list_auto_backups(&data).unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].file_name, names[4]);
        assert_eq!(listed[1].file_name, names[3]);
        assert_eq!(listed[2].file_name, names[2]);

        // keep = 99 clamps to 10.
        for _ in 0..12 {
            let _ = create_auto_backup(&data, 99).unwrap().unwrap();
        }
        assert_eq!(list_auto_backups(&data).unwrap().len(), MAX_AUTO_BACKUPS);
    }

    #[test]
    fn restore_round_trip_creates_pre_restore_safety_backup_and_preserves_non_saves() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let title = data.join(TITLE);

        write_save_slot(&data, "SARC0001", "v1", b"chapter-1-clean");
        write_file(&title.join("settings.ini"), b"[picture]\nframe_rate = 60\n");
        write_file(&title.join("Photos/sunset.jpg"), b"photo-bytes");
        write_file(&title.join("achievements.json"), b"{\"unlocked\":5}");

        let backup_v1 = create_auto_backup(&data, 5).unwrap().unwrap();

        // Advance saves to v2 and add another slot.
        write_save_slot(&data, "SARC0001", "v2", b"chapter-2-corrupt");
        write_save_slot(&data, "SARC0002", "v1", b"extra-slot");

        // Restore v1 backup.
        let restored_count = restore_auto_backup(&data, &backup_v1.file_name).unwrap();
        assert_eq!(restored_count, 2);

        // Active saves must now match v1 cleanly (v2 and SARC0002 must not remain to shadow v1!).
        let v1_blob = title
            .join("saves/0009000000000001/default/SARC0001~0123456789abcdef/v1/0");
        let v2_blob = title
            .join("saves/0009000000000001/default/SARC0001~0123456789abcdef/v2/0");
        let slot2_blob = title
            .join("saves/0009000000000001/default/SARC0002~0123456789abcdef/v1/0");
        assert_eq!(fs::read(&v1_blob).unwrap(), b"chapter-1-clean");
        assert!(!v2_blob.exists());
        assert!(!slot2_blob.exists());

        // Non-save files must remain 100% untouched!
        assert_eq!(
            fs::read_to_string(title.join("settings.ini")).unwrap(),
            "[picture]\nframe_rate = 60\n"
        );
        assert_eq!(fs::read(title.join("Photos/sunset.jpg")).unwrap(), b"photo-bytes");
        assert_eq!(
            fs::read_to_string(title.join("achievements.json")).unwrap(),
            "{\"unlocked\":5}"
        );

        // Pre-restore safety backup must exist and hold the v2 state!
        let backups = list_auto_backups(&data).unwrap();
        assert_eq!(backups.len(), 2);
        let safety = backups
            .iter()
            .find(|b| b.file_name.contains("-pre-restore"))
            .expect("pre-restore safety backup missing");
        assert_eq!(safety.file_count, 6); // v1 (2) + v2 (2) + SARC0002 (2)

        // Restoring the safety backup recovers v2!
        let recovered = restore_auto_backup(&data, &safety.file_name).unwrap();
        assert_eq!(recovered, 6);
        assert_eq!(fs::read(&v2_blob).unwrap(), b"chapter-2-corrupt");
        assert_eq!(fs::read(&slot2_blob).unwrap(), b"extra-slot");

        // Delete works and removes only the targeted backup.
        delete_auto_backup(&data, &backup_v1.file_name).unwrap();
        assert!(!backups_dir(&data).join(&backup_v1.file_name).exists());
        assert!(delete_auto_backup(&data, &backup_v1.file_name).is_err());
    }

    #[test]
    fn rejects_path_traversal_and_malicious_zip_entries() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        write_save_slot(&data, "SARC0001", "v1", b"original-save");
        let _ = create_auto_backup(&data, 5).unwrap().unwrap();

        for bad_name in [
            "",
            "../autosave-1.zip",
            "..\\autosave-1.zip",
            "sub/autosave-1.zip",
            "sub\\autosave-1.zip",
            "C:\\autosave-1.zip",
            "autosave-1..zip",
            "not-an-autosave.zip",
            "autosave-1.txt",
            "autosave-1.zip\0.zip",
        ] {
            assert!(
                restore_auto_backup(&data, bad_name).is_err(),
                "restore must reject {bad_name:?}"
            );
            assert!(
                delete_auto_backup(&data, bad_name).is_err(),
                "delete must reject {bad_name:?}"
            );
        }

        // Crafted ZIP with path traversal or disallowed file must fail WITHOUT modifying live saves.
        for evil_entry in [
            "../escaped.txt",
            "/etc/passwd",
            "saves/../../outside.txt",
            "settings.ini",
            "Photos/hack.jpg",
            "saves/CON/file",
        ] {
            let evil_name = "autosave-9999999999.zip";
            let evil_path = backups_dir(&data).join(evil_name);
            {
                let file = File::create(&evil_path).unwrap();
                let mut writer = ZipWriter::new(file);
                let opts = SimpleFileOptions::default();
                writer.start_file(evil_entry, opts).unwrap();
                writer.write_all(b"evil").unwrap();
                writer.finish().unwrap();
            }
            assert!(
                restore_auto_backup(&data, evil_name).is_err(),
                "restore must reject ZIP containing {evil_entry:?}"
            );
            fs::remove_file(&evil_path).unwrap();
        }

        // Original save remained untouched.
        let v1_blob = data
            .join(TITLE)
            .join("saves/0009000000000001/default/SARC0001~0123456789abcdef/v1/0");
        assert_eq!(fs::read(&v1_blob).unwrap(), b"original-save");
    }
}
