//! Save Profiles (#160): manage isolated save profiles under
//! `<data_dir>\7952987A\profiles\` with `<data_dir>\7952987A\profiles.json`.
//!
//! Safety invariants:
//! - Existing saves at `<data_dir>\7952987A\saves` are implicitly represented
//!   as `"default"` (`Default`) with zero files moved until the user switches.
//! - Every copy verifies file count and total byte count before any live rename.
//! - Switches, creations, and deletions stage on the same volume and roll back
//!   on any I/O failure so active saves are never left missing or half-written.
//! - Path traversal, Windows reserved names, and symlinks / NTFS reparse points
//!   are strictly rejected everywhere.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    save_import::{TITLE, linked, story_slots},
    settings::atomic_write,
};

pub const DEFAULT_PROFILE_ID: &str = "default";
pub const DEFAULT_PROFILE_NAME: &str = "Default";
const MAX_PROFILE_NAME_CHARS: usize = 48;

const RESERVED_WINDOWS_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveProfileInfo {
    pub id: String,
    pub name: String,
    pub created_at: u64,
    pub last_used_at: u64,
    pub save_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveProfilesList {
    pub active_id: String,
    pub profiles: Vec<SaveProfileInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesManifest {
    active_id: String,
    profiles: Vec<SaveProfileInfo>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn resolve_title_dir(data_dir: &Path, fallback_base: &Path) -> Result<PathBuf> {
    let root = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        crate::config::data_dir(data_dir)?
    };
    Ok(root.join(TITLE))
}

fn manifest_path(title_dir: &Path) -> PathBuf {
    title_dir.join("profiles.json")
}

fn profiles_root(title_dir: &Path) -> PathBuf {
    title_dir.join("profiles")
}

fn live_saves_dir(title_dir: &Path) -> PathBuf {
    title_dir.join("saves")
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

/// Validates and trims a user-facing profile display name.
pub fn validate_profile_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    ensure!(!name.is_empty(), "Enter a profile name.");
    ensure!(
        name.chars().count() <= MAX_PROFILE_NAME_CHARS,
        "Profile name must be at most {MAX_PROFILE_NAME_CHARS} characters."
    );
    ensure!(
        !name.contains("..") && !name.starts_with('.') && !name.ends_with('.'),
        "Profile name cannot contain path traversal or leading/trailing dots."
    );
    for ch in name.chars() {
        ensure!(
            !ch.is_control()
                && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'),
            "Profile name contains invalid character '{ch}'."
        );
    }
    ensure!(
        !is_reserved_windows_name(name),
        "Profile name '{name}' is reserved by Windows."
    );
    Ok(name.to_owned())
}

/// Validates an internal profile ID used as a single folder name under `profiles/`.
pub fn validate_profile_id(id: &str) -> Result<()> {
    ensure!(!id.is_empty() && id.len() <= 40, "Invalid save profile ID.");
    let bytes = id.as_bytes();
    ensure!(
        bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit(),
        "Invalid save profile ID."
    );
    ensure!(
        bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'),
        "Invalid save profile ID."
    );
    ensure!(!is_reserved_windows_name(id), "Invalid save profile ID.");
    Ok(())
}

fn slugify_profile_id(name: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !slug.is_empty() && !prev_dash
        {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() || slug == DEFAULT_PROFILE_ID || is_reserved_windows_name(&slug) {
        "profile".to_owned()
    } else {
        slug
    }
}

fn allocate_profile_id(name: &str, existing: &[SaveProfileInfo], profiles_dir: &Path) -> Result<String> {
    let base = slugify_profile_id(name);
    for suffix in 1u32..=9999 {
        let candidate = if suffix == 1 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        if validate_profile_id(&candidate).is_err() {
            continue;
        }
        let in_manifest = existing
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(&candidate));
        let on_disk = match fs::symlink_metadata(profiles_dir.join(&candidate)) {
            Ok(_) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err).context("Checking profile directory collision"),
        };
        if !in_manifest && !on_disk {
            return Ok(candidate);
        }
    }
    bail!("Could not allocate a unique save profile ID.")
}

fn default_manifest(title_dir: &Path) -> ProfilesManifest {
    let live = live_saves_dir(title_dir);
    let (slots, newest) = if live.is_dir() {
        story_slots(&live)
    } else {
        (0, 0)
    };
    let ts = if newest > 0 { newest } else { 0 };
    ProfilesManifest {
        active_id: DEFAULT_PROFILE_ID.to_owned(),
        profiles: vec![SaveProfileInfo {
            id: DEFAULT_PROFILE_ID.to_owned(),
            name: DEFAULT_PROFILE_NAME.to_owned(),
            created_at: ts,
            last_used_at: ts,
            save_count: slots,
        }],
    }
}

fn load_manifest(title_dir: &Path) -> Result<ProfilesManifest> {
    let path = manifest_path(title_dir);
    let Some(meta) = ensure_not_linked_if_exists(&path)? else {
        return Ok(default_manifest(title_dir));
    };
    ensure!(meta.is_file(), "profiles.json must be a regular file.");
    let bytes = fs::read(&path).with_context(|| format!("Reading {}", path.display()))?;
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let manifest: ProfilesManifest =
        serde_json::from_slice(json).with_context(|| format!("Parsing {}", path.display()))?;
    validate_profile_id(&manifest.active_id)?;
    for p in &manifest.profiles {
        validate_profile_id(&p.id)?;
    }
    ensure!(
        manifest.profiles.iter().any(|p| p.id == DEFAULT_PROFILE_ID),
        "profiles.json is missing the default profile."
    );
    ensure!(
        manifest.profiles.iter().any(|p| p.id == manifest.active_id),
        "profiles.json active profile '{}' does not exist.",
        manifest.active_id
    );
    Ok(manifest)
}

fn serialize_manifest(manifest: &ProfilesManifest) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(manifest)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn save_manifest(title_dir: &Path, manifest: &ProfilesManifest) -> Result<()> {
    let bytes = serialize_manifest(manifest)?;
    atomic_write(&manifest_path(title_dir), &bytes)
}

fn refresh_counts(title_dir: &Path, manifest: &mut ProfilesManifest) {
    let live = live_saves_dir(title_dir);
    let root = profiles_root(title_dir);
    for profile in &mut manifest.profiles {
        let dir = if profile.id == manifest.active_id {
            live.clone()
        } else {
            root.join(&profile.id)
        };
        profile.save_count = if dir.is_dir() { story_slots(&dir).0 } else { 0 };
    }
}

/// Counts regular files and total bytes in `root`, strictly rejecting any
/// symlinks, NTFS reparse points, or special entries.
fn measure_plain_tree(root: &Path) -> Result<(u64, u64)> {
    let root_meta = fs::symlink_metadata(root)
        .with_context(|| format!("Inspecting {}", root.display()))?;
    ensure!(
        root_meta.is_dir() && !linked(&root_meta),
        "Expected a regular directory without links at {}",
        root.display()
    );
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("Reading {}", dir.display()))? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("Inspecting {}", path.display()))?;
            if linked(&meta) || !(meta.is_file() || meta.is_dir()) {
                bail!(
                    "Refusing to process symlink, reparse point, or special file: {}",
                    path.display()
                );
            }
            if meta.is_dir() {
                pending.push(path);
            } else {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    Ok((files, bytes))
}

/// Copies a directory tree from `from` to `to` (which must not yet exist),
/// rejecting symlinks/reparse points and verifying file count + byte total.
fn copy_and_verify_tree(from: &Path, to: &Path) -> Result<(u64, u64)> {
    let (expected_files, expected_bytes) = measure_plain_tree(from)?;
    let mut copied_files = 0u64;
    let mut copied_bytes = 0u64;
    let mut pending = vec![(from.to_owned(), to.to_owned())];
    while let Some((src, dst)) = pending.pop() {
        fs::create_dir(&dst).with_context(|| format!("Creating {}", dst.display()))?;
        for entry in fs::read_dir(&src).with_context(|| format!("Reading {}", src.display()))? {
            let entry = entry?;
            let src_path = entry.path();
            let dst_path = dst.join(entry.file_name());
            let meta = fs::symlink_metadata(&src_path)
                .with_context(|| format!("Inspecting {}", src_path.display()))?;
            if linked(&meta) || !(meta.is_file() || meta.is_dir()) {
                bail!(
                    "Refusing to copy symlink, reparse point, or special file: {}",
                    src_path.display()
                );
            }
            if meta.is_dir() {
                pending.push((src_path, dst_path));
            } else {
                let written = fs::copy(&src_path, &dst_path)
                    .with_context(|| format!("Copying {}", src_path.display()))?;
                copied_files = copied_files.saturating_add(1);
                copied_bytes = copied_bytes.saturating_add(written);
            }
        }
    }
    let (verified_files, verified_bytes) = measure_plain_tree(to)?;
    ensure!(
        copied_files == expected_files
            && copied_bytes == expected_bytes
            && verified_files == expected_files
            && verified_bytes == expected_bytes,
        "Save verification mismatch (expected {expected_files} files / {expected_bytes} bytes, verified {verified_files} files / {verified_bytes} bytes)."
    );
    Ok((verified_files, verified_bytes))
}

/// Recursively deletes a directory tree only after verifying zero symlinks or
/// reparse points exist inside it.
fn remove_plain_tree(root: &Path) -> Result<()> {
    let _ = measure_plain_tree(root)?;
    fs::remove_dir_all(root).with_context(|| format!("Removing {}", root.display()))
}

/// Lists all save profiles without moving files or writing `profiles.json`.
pub fn list(title_dir: &Path) -> Result<SaveProfilesList> {
    let _ = ensure_plain_dir_if_exists(title_dir)?;
    let mut manifest = load_manifest(title_dir)?;
    refresh_counts(title_dir, &mut manifest);
    Ok(SaveProfilesList {
        active_id: manifest.active_id,
        profiles: manifest.profiles,
    })
}

/// Creates a new save profile under `<title_dir>\profiles\<id>`, optionally
/// copying the current live saves. Never modifies live saves.
pub fn create(title_dir: &Path, name: &str, copy_current: bool) -> Result<SaveProfilesList> {
    let name = validate_profile_name(name)?;
    let _ = ensure_plain_dir_if_exists(title_dir)?;
    fs::create_dir_all(title_dir).with_context(|| format!("Creating {}", title_dir.display()))?;
    let mut manifest = load_manifest(title_dir)?;
    ensure!(
        !manifest
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name)),
        "A save profile named '{name}' already exists."
    );

    let root = profiles_root(title_dir);
    let _ = ensure_plain_dir_if_exists(&root)?;
    fs::create_dir_all(&root).with_context(|| format!("Creating {}", root.display()))?;

    let id = allocate_profile_id(&name, &manifest.profiles, &root)?;
    let target_dir = root.join(&id);
    let live = live_saves_dir(title_dir);
    let has_live = ensure_plain_dir_if_exists(&live)?;

    let staging = tempfile::tempdir_in(&root)?;
    let staged = staging.path().join("new-profile");
    if copy_current && has_live {
        copy_and_verify_tree(&live, &staged).context("Cloning current saves for new profile")?;
    } else {
        fs::create_dir(&staged).context("Creating empty profile folder")?;
    }

    let now = now_secs();
    let count = story_slots(&staged).0;
    fs::rename(&staged, &target_dir)
        .with_context(|| format!("Finalizing profile directory {}", target_dir.display()))?;

    manifest.profiles.push(SaveProfileInfo {
        id: id.clone(),
        name,
        created_at: now,
        last_used_at: now,
        save_count: count,
    });
    if let Err(err) = save_manifest(title_dir, &manifest) {
        let _ = remove_plain_tree(&target_dir);
        return Err(err);
    }

    refresh_counts(title_dir, &mut manifest);
    Ok(SaveProfilesList {
        active_id: manifest.active_id,
        profiles: manifest.profiles,
    })
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum FailPoint {
    None,
    RetireTarget,
    InstallTarget,
    CommitBackup,
    WriteManifest,
}

/// Switches the active save profile transactionally:
/// 1. Copies & verifies current live saves to a staging backup.
/// 2. Copies & verifies the target profile to a staging restore folder.
/// 3. Performs same-volume renames and atomic `profiles.json` commit, rolling
///    back every rename on any I/O error.
pub fn switch(title_dir: &Path, target_id: &str) -> Result<SaveProfilesList> {
    #[cfg(test)]
    {
        switch_impl(title_dir, target_id, FailPoint::None)
    }
    #[cfg(not(test))]
    {
        switch_impl(title_dir, target_id)
    }
}

fn switch_impl(
    title_dir: &Path,
    target_id: &str,
    #[cfg(test)] fail_point: FailPoint,
) -> Result<SaveProfilesList> {
    validate_profile_id(target_id)?;
    let _ = ensure_plain_dir_if_exists(title_dir)?;
    let mut manifest = load_manifest(title_dir)?;
    ensure!(
        manifest.profiles.iter().any(|p| p.id == target_id),
        "Save profile '{target_id}' does not exist."
    );
    if manifest.active_id == target_id {
        refresh_counts(title_dir, &mut manifest);
        return Ok(SaveProfilesList {
            active_id: manifest.active_id,
            profiles: manifest.profiles,
        });
    }

    let current_id = manifest.active_id.clone();
    let live = live_saves_dir(title_dir);
    let root = profiles_root(title_dir);
    let current_slot = root.join(&current_id);
    let target_slot = root.join(target_id);

    ensure!(
        ensure_plain_dir_if_exists(&root)?,
        "Profiles directory is missing: {}",
        root.display()
    );
    ensure!(
        ensure_plain_dir_if_exists(&target_slot)?,
        "Save profile folder is missing: {}",
        target_slot.display()
    );
    let had_live = ensure_plain_dir_if_exists(&live)?;
    if ensure_plain_dir_if_exists(&current_slot)? {
        let is_empty = fs::read_dir(&current_slot)?.next().is_none();
        ensure!(
            is_empty,
            "Backup folder {} already contains files. Refusing to overwrite it.",
            current_slot.display()
        );
        fs::remove_dir(&current_slot)?;
    }

    // Stage and verify BOTH directions on the same volume before touching live saves.
    let staging = tempfile::tempdir_in(title_dir)?;
    let staged_backup = staging.path().join("backup");
    let staged_restore = staging.path().join("restore");
    let old_live = staging.path().join("old_live");
    let old_target = staging.path().join("old_target");

    if had_live {
        copy_and_verify_tree(&live, &staged_backup)
            .context("Backing up current active saves")?;
    } else {
        fs::create_dir(&staged_backup).context("Staging empty profile backup")?;
    }
    copy_and_verify_tree(&target_slot, &staged_restore)
        .context("Staging target save profile")?;

    // Build updated manifest bytes in memory before mutating live directories.
    let now = now_secs();
    manifest.active_id = target_id.to_owned();
    for profile in &mut manifest.profiles {
        if profile.id == current_id {
            profile.save_count = story_slots(&staged_backup).0;
        } else if profile.id == target_id {
            profile.last_used_at = now;
            profile.save_count = story_slots(&staged_restore).0;
        }
    }
    let manifest_bytes = serialize_manifest(&manifest)?;

    // Retire target_slot BEFORE touching live saves or committing profiles.json so
    // a locked target folder fails cleanly without leaving stale files under
    // `profiles/<active_id>` that would wedge future switches.
    let retire_result: io::Result<()> = (|| {
        #[cfg(test)]
        if fail_point == FailPoint::RetireTarget {
            return Err(io::Error::other("simulated retire target failure"));
        }
        fs::rename(&target_slot, &old_target)
    })();
    if let Err(err) = retire_result {
        return Err(err).with_context(|| {
            format!(
                "Preparing target save profile {}",
                target_slot.display()
            )
        });
    }

    // Transactional rename sequence with full rollback on error.
    if had_live
        && let Err(err) = fs::rename(&live, &old_live)
    {
        let _ = fs::rename(&old_target, &target_slot);
        return Err(err).with_context(|| format!("Moving active saves {}", live.display()));
    }

    let install_result: io::Result<()> = (|| {
        #[cfg(test)]
        if fail_point == FailPoint::InstallTarget {
            return Err(io::Error::other("simulated install target failure"));
        }
        fs::rename(&staged_restore, &live)
    })();
    if let Err(err) = install_result {
        if had_live {
            let _ = fs::rename(&old_live, &live);
        }
        let _ = fs::rename(&old_target, &target_slot);
        return Err(err).context("Activating target save profile");
    }

    let backup_result: io::Result<()> = (|| {
        #[cfg(test)]
        if fail_point == FailPoint::CommitBackup {
            return Err(io::Error::other("simulated commit backup failure"));
        }
        fs::rename(&staged_backup, &current_slot)
    })();
    if let Err(err) = backup_result {
        let _ = fs::rename(&live, staging.path().join("rollback_live"));
        if had_live {
            let _ = fs::rename(&old_live, &live);
        }
        let _ = fs::rename(&old_target, &target_slot);
        return Err(err).context("Storing previous save profile backup");
    }

    let manifest_result: Result<()> = (|| {
        #[cfg(test)]
        if fail_point == FailPoint::WriteManifest {
            bail!("simulated manifest write failure");
        }
        atomic_write(&manifest_path(title_dir), &manifest_bytes)
    })();
    if let Err(err) = manifest_result {
        let _ = fs::rename(&current_slot, staging.path().join("rollback_backup"));
        let _ = fs::rename(&live, staging.path().join("rollback_live"));
        if had_live {
            let _ = fs::rename(&old_live, &live);
        }
        let _ = fs::rename(&old_target, &target_slot);
        return Err(err).context("Committing profiles.json (rolled back save swap)");
    }

    refresh_counts(title_dir, &mut manifest);
    Ok(SaveProfilesList {
        active_id: manifest.active_id,
        profiles: manifest.profiles,
    })
}

/// Renames a profile's display name without moving any save folders.
pub fn rename(title_dir: &Path, id: &str, new_name: &str) -> Result<SaveProfilesList> {
    validate_profile_id(id)?;
    let new_name = validate_profile_name(new_name)?;
    let _ = ensure_plain_dir_if_exists(title_dir)?;
    fs::create_dir_all(title_dir).with_context(|| format!("Creating {}", title_dir.display()))?;
    let mut manifest = load_manifest(title_dir)?;
    ensure!(
        manifest.profiles.iter().any(|p| p.id == id),
        "Save profile '{id}' does not exist."
    );
    ensure!(
        !manifest
            .profiles
            .iter()
            .any(|p| p.id != id && p.name.eq_ignore_ascii_case(&new_name)),
        "A save profile named '{new_name}' already exists."
    );
    for profile in &mut manifest.profiles {
        if profile.id == id {
            profile.name = new_name;
            break;
        }
    }
    save_manifest(title_dir, &manifest)?;
    refresh_counts(title_dir, &mut manifest);
    Ok(SaveProfilesList {
        active_id: manifest.active_id,
        profiles: manifest.profiles,
    })
}

/// Deletes an inactive, non-default save profile transactionally.
pub fn delete(title_dir: &Path, id: &str) -> Result<SaveProfilesList> {
    validate_profile_id(id)?;
    ensure!(
        id != DEFAULT_PROFILE_ID,
        "The default save profile cannot be deleted."
    );
    let _ = ensure_plain_dir_if_exists(title_dir)?;
    let mut manifest = load_manifest(title_dir)?;
    ensure!(
        manifest.active_id != id,
        "Cannot delete the active save profile. Switch to another profile first."
    );
    let idx = manifest
        .profiles
        .iter()
        .position(|p| p.id == id)
        .with_context(|| format!("Save profile '{id}' does not exist."))?;

    let root = profiles_root(title_dir);
    let has_root = ensure_plain_dir_if_exists(&root)?;
    let slot = root.join(id);
    let had_slot = if has_root {
        ensure_plain_dir_if_exists(&slot)?
    } else {
        false
    };
    if had_slot {
        // Verify no symlinks/reparse points exist anywhere inside before deleting.
        let _ = measure_plain_tree(&slot)?;
    }

    let staging = tempfile::tempdir_in(title_dir)?;
    let parked = staging.path().join("deleted-profile");
    if had_slot {
        fs::rename(&slot, &parked)
            .with_context(|| format!("Removing profile folder {}", slot.display()))?;
    }

    manifest.profiles.remove(idx);
    if let Err(err) = save_manifest(title_dir, &manifest) {
        if had_slot {
            let _ = fs::rename(&parked, &slot);
        }
        return Err(err);
    }

    refresh_counts(title_dir, &mut manifest);
    Ok(SaveProfilesList {
        active_id: manifest.active_id,
        profiles: manifest.profiles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_import::save_layout;

    fn write_file(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn write_story_slot(saves_root: &Path, slot_name: &str, payload: &[u8]) {
        let game = saves_root.join("0009000000000001").join("default");
        let version = save_layout::container_dir(&game, slot_name).join("v1");
        write_file(
            &version.join("manifest"),
            &save_layout::manifest(slot_name, "", &["save"]),
        );
        write_file(&version.join("0"), payload);
    }

    fn read_story_slot(saves_root: &Path, slot_name: &str) -> Vec<u8> {
        let game = saves_root.join("0009000000000001").join("default");
        let version = save_layout::container_dir(&game, slot_name).join("v1");
        fs::read(version.join("0")).unwrap()
    }

    #[test]
    fn list_represents_existing_saves_as_default_without_moving_or_writing_anything() {
        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        let live = live_saves_dir(&title);
        write_story_slot(&live, "SARC0001", b"original-save");

        let listed = list(&title).unwrap();
        assert_eq!(listed.active_id, "default");
        assert_eq!(listed.profiles.len(), 1);
        assert_eq!(listed.profiles[0].id, "default");
        assert_eq!(listed.profiles[0].name, "Default");
        assert_eq!(listed.profiles[0].save_count, 1);

        // Zero files moved or created.
        assert!(!manifest_path(&title).exists());
        assert!(!profiles_root(&title).exists());
        assert_eq!(read_story_slot(&live, "SARC0001"), b"original-save");

        // JSON shape check (camelCase).
        let json = serde_json::to_value(&listed).unwrap();
        assert_eq!(json["activeId"], "default");
        assert_eq!(json["profiles"][0]["saveCount"], 1);
    }

    #[test]
    fn create_switch_rename_and_delete_round_trip_without_losing_saves() {
        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        let live = live_saves_dir(&title);
        write_story_slot(&live, "SARC0001", b"main-story-progress");

        // Create a cloned profile + a fresh empty profile.
        let after_clone = create(&title, "Modded Run", true).unwrap();
        assert_eq!(after_clone.active_id, "default");
        assert_eq!(after_clone.profiles.len(), 2);
        let modded_id = after_clone.profiles[1].id.clone();
        assert_eq!(modded_id, "modded-run");
        assert_eq!(after_clone.profiles[1].save_count, 1);

        let after_empty = create(&title, "Speedrun", false).unwrap();
        assert_eq!(after_empty.profiles.len(), 3);
        let speedrun_id = after_empty.profiles[2].id.clone();
        assert_eq!(speedrun_id, "speedrun");
        assert_eq!(after_empty.profiles[2].save_count, 0);

        // Switch to empty Speedrun profile: original saves move safely to profiles/default.
        let on_speedrun = switch(&title, &speedrun_id).unwrap();
        assert_eq!(on_speedrun.active_id, speedrun_id);
        assert_eq!(story_slots(&live).0, 0);
        assert_eq!(
            read_story_slot(&profiles_root(&title).join("default"), "SARC0001"),
            b"main-story-progress"
        );
        assert!(!profiles_root(&title).join(&speedrun_id).exists());

        // Write a new save in Speedrun profile, then switch to Modded Run.
        write_story_slot(&live, "SARC0002", b"speedrun-save");
        let on_modded = switch(&title, &modded_id).unwrap();
        assert_eq!(on_modded.active_id, modded_id);
        assert_eq!(read_story_slot(&live, "SARC0001"), b"main-story-progress");
        assert_eq!(
            read_story_slot(&profiles_root(&title).join(&speedrun_id), "SARC0002"),
            b"speedrun-save"
        );

        // Mutate live Modded Run save, switch back to Default, verify complete isolation!
        write_story_slot(&live, "SARC0001", b"modded-progress");
        let back_default = switch(&title, "default").unwrap();
        assert_eq!(back_default.active_id, "default");
        assert_eq!(read_story_slot(&live, "SARC0001"), b"main-story-progress");
        assert_eq!(
            read_story_slot(&profiles_root(&title).join(&modded_id), "SARC0001"),
            b"modded-progress"
        );

        // Rename inactive profile and verify duplicate name rejection.
        let renamed = rename(&title, &speedrun_id, "Any% Run").unwrap();
        assert_eq!(
            renamed.profiles.iter().find(|p| p.id == speedrun_id).unwrap().name,
            "Any% Run"
        );
        assert!(rename(&title, &speedrun_id, "default").is_err());

        // Cannot delete default or active profile!
        assert!(delete(&title, "default").is_err());
        switch(&title, &modded_id).unwrap();
        assert!(delete(&title, &modded_id).is_err());
        assert!(delete(&title, "default").is_err());

        // Can delete inactive non-default profile.
        let after_del = delete(&title, &speedrun_id).unwrap();
        assert_eq!(after_del.profiles.len(), 2);
        assert!(!profiles_root(&title).join(&speedrun_id).exists());
    }

    #[test]
    fn switch_rolls_back_cleanly_on_io_error_at_every_commit_stage() {
        for fail_point in [
            FailPoint::RetireTarget,
            FailPoint::InstallTarget,
            FailPoint::CommitBackup,
            FailPoint::WriteManifest,
        ] {
            let temp = tempfile::tempdir().unwrap();
            let title = temp.path().join(TITLE);
            let live = live_saves_dir(&title);
            write_story_slot(&live, "SARC0001", b"precious-default-save");

            let created = create(&title, "Second", false).unwrap();
            let second_id = created.profiles[1].id.clone();
            write_story_slot(
                &profiles_root(&title).join(&second_id),
                "SARC0002",
                b"precious-second-save",
            );

            let err = switch_impl(&title, &second_id, fail_point).unwrap_err();
            assert!(!err.to_string().is_empty());

            // Active profile, live saves, and target profile must ALL be 100% intact!
            let state = list(&title).unwrap();
            assert_eq!(state.active_id, "default");
            assert_eq!(read_story_slot(&live, "SARC0001"), b"precious-default-save");
            assert_eq!(
                read_story_slot(&profiles_root(&title).join(&second_id), "SARC0002"),
                b"precious-second-save"
            );
            assert!(!profiles_root(&title).join("default").exists());
        }
    }

    #[test]
    fn rejects_path_traversal_invalid_names_and_reserved_windows_names() {
        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        for bad_name in [
            "",
            "   ",
            "../escape",
            "..\\escape",
            "a/b",
            "a\\b",
            "a:b",
            "bad*name",
            ".hidden",
            "trailing.",
            "CON",
            "nul.txt",
            "COM1",
            "lpt9",
            "has\0null",
            "has\nnewline",
            &"x".repeat(49),
        ] {
            assert!(
                create(&title, bad_name, false).is_err(),
                "expected error for profile name {bad_name:?}"
            );
        }
        for bad_id in ["", "../default", "a/b", "a\\b", "-bad", "UPPER", "con", "nul"] {
            assert!(switch(&title, bad_id).is_err(), "switch {bad_id:?}");
            assert!(rename(&title, bad_id, "Valid").is_err(), "rename {bad_id:?}");
            assert!(delete(&title, bad_id).is_err(), "delete {bad_id:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_reparse_point_junction_inside_saves_or_profiles() {
        use std::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        let live = live_saves_dir(&title);
        let outside = temp.path().join("outside");
        write_file(&outside.join("secret.txt"), b"outside");
        fs::create_dir_all(&live).unwrap();

        let junction = live.join("link");
        let status = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J should succeed in temp dir");

        let err = create(&title, "Linked Clone", true).unwrap_err();
        assert!(
            format!("{err:#}").to_ascii_lowercase().contains("reparse")
                || format!("{err:#}").to_ascii_lowercase().contains("symlink"),
            "{err:#}"
        );
        // Outside target untouched!
        assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"outside");
    }

    #[cfg(windows)]
    #[test]
    fn delete_rejects_junction_profiles_root_without_touching_external_target() {
        use std::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        let outside = temp.path().join("external-profiles");
        write_file(&outside.join("victim").join("important.txt"), b"keep-me");
        fs::create_dir_all(&title).unwrap();

        // Point `<title>\profiles` itself at an external directory via NTFS junction.
        let profiles_link = profiles_root(&title);
        let status = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &profiles_link.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J should succeed in temp dir");

        let manifest = ProfilesManifest {
            active_id: DEFAULT_PROFILE_ID.to_owned(),
            profiles: vec![
                SaveProfileInfo {
                    id: DEFAULT_PROFILE_ID.to_owned(),
                    name: DEFAULT_PROFILE_NAME.to_owned(),
                    created_at: 1,
                    last_used_at: 1,
                    save_count: 0,
                },
                SaveProfileInfo {
                    id: "victim".to_owned(),
                    name: "Victim".to_owned(),
                    created_at: 2,
                    last_used_at: 2,
                    save_count: 0,
                },
            ],
        };
        save_manifest(&title, &manifest).unwrap();

        let err = delete(&title, "victim").unwrap_err();
        assert!(
            format!("{err:#}").to_ascii_lowercase().contains("reparse")
                || format!("{err:#}").to_ascii_lowercase().contains("symlink"),
            "{err:#}"
        );
        // External folder and its file must remain 100% untouched!
        assert_eq!(
            fs::read(outside.join("victim").join("important.txt")).unwrap(),
            b"keep-me"
        );
    }

    #[test]
    fn switching_works_even_before_any_live_saves_exist() {
        let temp = tempfile::tempdir().unwrap();
        let title = temp.path().join(TITLE);
        let created = create(&title, "Fresh Run", false).unwrap();
        let fresh_id = created.profiles[1].id.clone();

        let switched = switch(&title, &fresh_id).unwrap();
        assert_eq!(switched.active_id, fresh_id);
        assert!(live_saves_dir(&title).is_dir());
        assert!(profiles_root(&title).join("default").is_dir());

        write_story_slot(&live_saves_dir(&title), "SARC0001", b"fresh-save");
        let back = switch(&title, "default").unwrap();
        assert_eq!(back.active_id, "default");
        assert_eq!(story_slots(&live_saves_dir(&title)).0, 0);
        assert_eq!(
            read_story_slot(&profiles_root(&title).join(&fresh_id), "SARC0001"),
            b"fresh-save"
        );
    }
}
