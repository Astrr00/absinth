//! Manage the core's two native search locations and VISE's independent loader.
//! Only rename files discovered in a fresh scan. Never load a mod into the launcher.

use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::{config::Config, settings::atomic_write};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModList {
    pub folders: Vec<ModFolder>,
    pub mods: Vec<ModEntry>,
    pub vise: Option<Vise>,
    pub no_mods: bool,
    pub warnings: Vec<String>,
    pub conflicts: Vec<ModConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModConflict {
    pub file_name: String,
    pub kind: String,
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModInstallReport {
    pub installed: Vec<String>,
    pub overwritten: Vec<String>,
    pub skipped: Vec<String>,
    pub target_dir: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModProfile {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub disable_native_mods: bool,
    pub vise_enabled: bool,
    pub disabled_mods: Vec<String>,
    pub disabled_vise_plugins: Vec<String>,
    pub disabled_vise_scripts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModProfileApplyResult {
    pub profile_name: String,
    pub disable_native_mods: bool,
    pub changed_count: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredModProfiles {
    profiles: Vec<ModProfile>,
}

pub const VANILLA_PROFILE_ID: &str = "vanilla";
pub const COOP_SAFE_PROFILE_ID: &str = "coop-safe";
const MAX_MOD_PROFILE_NAME_CHARS: usize = 64;
const MAX_MOD_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_MOD_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MOD_ARCHIVE_ENTRIES: usize = 512;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModFolder {
    pub path: PathBuf,
    pub exists: bool,
    pub default: bool,
    pub from_env: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModEntry {
    pub name: String,
    pub path: PathBuf,
    pub folder: PathBuf,
    pub kind: String,
    pub enabled: bool,
    pub size: u64,
    pub conflict: bool,
    pub shadowed: bool,
    pub via_vice_hook: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Vise {
    pub dir: PathBuf,
    pub enabled: bool,
    pub can_toggle: bool,
    pub plugins_dir: PathBuf,
    pub scripts_dir: PathBuf,
    pub watch: bool,
    pub plugins: Vec<ViseItem>,
    pub scripts: Vec<ViseItem>,
}

#[derive(Debug, Serialize)]
pub struct ViseItem {
    pub name: String,
    pub enabled: bool,
    pub size: u64,
    pub conflict: bool,
    #[serde(skip)]
    path: PathBuf,
}

fn safe_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|rest| {
                matches!(
                    rest,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

#[cfg(windows)]
fn is_reparse_point(attributes: u32) -> bool {
    attributes & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT, including junctions
}

// symlink_metadata also sees dangling links, which must never count as free names.
fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("Checking {}", path.display())),
    };
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        is_reparse_point(meta.file_attributes())
    };
    #[cfg(not(windows))]
    let linked = meta.is_symlink();
    ensure!(
        !linked,
        "Linked paths cannot be managed: {}",
        path.display()
    );
    Ok(Some(meta))
}

/// Check each ancestor before descending. Missing directories are allowed only for
/// the fixed default folder and safe relative VISE folders, which Open can create.
fn check_dir(dir: &Path) -> Result<bool> {
    ensure!(
        dir.is_absolute() && dir.parent().is_some(),
        "Choose a local folder, not a drive root"
    );
    #[cfg(windows)]
    ensure!(
        matches!(dir.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))),
        "Choose a local drive path"
    );
    for part in dir.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => (),
            Component::Normal(name) if name.to_str().is_some_and(safe_name) => (),
            _ => bail!("Unsafe folder path: {}", dir.display()),
        }
    }
    let ancestors: Vec<_> = dir.ancestors().collect();
    for path in ancestors.into_iter().rev() {
        let Some(meta) = metadata(path)? else {
            return Ok(false);
        };
        ensure!(meta.is_dir(), "{} is not a directory", path.display());
    }
    Ok(true)
}

fn runner(config: &Config) -> Result<&Path> {
    let exe = &config.paths.larp_exe;
    let dir = exe.parent().context("Select vodka.exe first")?;
    ensure!(
        check_dir(dir)?
            && exe
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(safe_name)
            && exe
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            && metadata(exe)?.is_some_and(|m| m.is_file()),
        "Select an existing runner executable"
    );
    crate::config::validate_runner_target(exe)?;
    Ok(dir)
}

fn runtime_folder(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "d3d12"
            | "dlss"
            | "dlss-int8"
            | "fsr"
            | "mfg"
            | "streamline"
            | "xess"
            | "shader-replace"
            | "runtimes"
            | "runtime"
            | "system32"
            | "syswow64"
            | "winsxs"
    )
}

fn runtime_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".exe")
        || matches!(
            name.as_str(),
            "sdl3.dll"
                | "vise_core.dll"
                | "xinput1_4.dll"
                | "d3d12core.dll"
                | "mfgunlocker.dll"
                | "kernel32.dll"
                | "ntdll.dll"
                | "user32.dll"
        )
        || ["nvngx_dlss", "libxess", "sl.", "amd_fidelityfx_"]
            .iter()
            .any(|prefix| name.starts_with(prefix) && name.ends_with(".dll"))
}

/// The core loads every DLL in the selected folder. Apply the same checks to
/// inherited environment values, selections and saved paths immediately before launch.
pub fn validate_extra_dir(config: &Config, path: &Path) -> Result<PathBuf> {
    ensure!(check_dir(path)?, "Choose an existing mods folder");
    let resolved = path.canonicalize()?;
    let paths = &config.paths;
    let runner_dir = paths.larp_exe.parent().filter(|p| p.is_absolute());
    let is_default = runner_dir.is_some_and(|dir| {
        let default = dir.join("mods");
        check_dir(&default).is_ok_and(|exists| exists)
            && default.canonicalize().is_ok_and(|p| p == resolved)
    });
    let inside =
        |p: &Path| p.is_absolute() && p.canonicalize().is_ok_and(|p| resolved.starts_with(p));
    for var in [
        "SystemRoot",
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
    ] {
        if let Some(root) = env::var_os(var) {
            ensure!(
                !inside(Path::new(&root)),
                "Choose a user mods folder outside system directories"
            );
        }
    }
    let reserved = resolved
        .ancestors()
        .filter_map(Path::file_name)
        .filter_map(|p| p.to_str())
        .any(|s| {
            runtime_folder(s)
                || matches!(
                    s.to_ascii_lowercase().as_str(),
                    "windows" | "program files" | "program files (x86)" | "programdata"
                )
        });
    ensure!(
        !reserved
            && ![&paths.data_dir, &paths.cache_dir, &paths.shader_replace]
                .iter()
                .any(|p| inside(p))
            && !config.launch.mfg_unlocker.parent().is_some_and(inside),
        "Choose a dedicated mods folder outside runtime, data and system folders"
    );
    ensure!(
        (is_default || (!inside(&paths.game_dir) && !runner_dir.is_some_and(inside)))
            && !paths.game_dir.canonicalize().is_ok_and(|p| p == resolved),
        "Choose a separate mods folder outside the runner and game directories"
    );
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("Invalid file name in mods folder"))?;
        let (base, _) = loaded_name(&name);
        ensure!(
            !runtime_file(base),
            "Choose a dedicated mods folder without runtime files or executables ({name})"
        );
        if native_kind(base).is_some() {
            ensure!(
                safe_name(base) && metadata(&entry.path())?.is_some_and(|m| m.is_file()),
                "Invalid mod file: {name}"
            );
        }
    }
    Ok(path.to_owned())
}

fn resolve_extra(config: &Config, inherited: Option<PathBuf>) -> Result<Option<PathBuf>> {
    let selected = &config.paths.mods_dir;
    let dir = if selected.as_os_str().is_empty() {
        inherited.filter(|p| !p.as_os_str().is_empty())
    } else {
        Some(selected.clone())
    };
    dir.map(|dir| validate_extra_dir(config, &dir)).transpose()
}

pub fn extra_dir(config: &Config) -> Result<Option<PathBuf>> {
    resolve_extra(config, env::var_os("LARP_MODS_DIR").map(PathBuf::from))
}

fn loaded_name(name: &str) -> (&str, bool) {
    match name.rsplit_once('.') {
        Some((base, suffix))
            if suffix.eq_ignore_ascii_case("off") || suffix.eq_ignore_ascii_case("disabled") =>
        {
            (base, false)
        }
        _ => (name, true),
    }
}

fn ext_is(name: &str, ext: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

fn native_kind(name: &str) -> Option<&'static str> {
    ["dll", "asi"].into_iter().find(|k| ext_is(name, k))
}

/// VISE accepts a .disabled subdirectory as well as locally parked .off files.
/// A single logical name with multiple copies has no unambiguous toggle.
fn scan(dir: &Path, vise_ext: Option<&str>) -> Result<Vec<ViseItem>> {
    let mut items = Vec::new();
    let mut counts = HashMap::new();
    for parked in [false, true] {
        if parked && vise_ext.is_none() {
            break;
        }
        let folder = if parked {
            dir.join(".disabled")
        } else {
            dir.to_owned()
        };
        if !check_dir(&folder)? {
            continue;
        }
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let Ok(file) = entry.file_name().into_string() else {
                continue;
            };
            let (name, active) = loaded_name(&file);
            let supported = match vise_ext {
                Some(ext) => ext_is(name, ext),
                None => native_kind(name).is_some(),
            };
            if (parked && !active) || !supported || !safe_name(name) {
                continue;
            }
            let path = entry.path();
            let meta =
                metadata(&path)?.context("Mod disappeared during scan. Refresh the list.")?;
            if !meta.is_file() {
                continue;
            }
            *counts.entry(name.to_lowercase()).or_insert(0_usize) += 1;
            items.push(ViseItem {
                name: name.into(),
                enabled: active && !parked,
                path,
                size: meta.len(),
                conflict: false,
            });
        }
    }
    for item in &mut items {
        item.conflict = counts[&item.name.to_lowercase()] > 1;
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(items)
}

fn native_folders(
    config: &Config,
    extra: Result<Option<PathBuf>>,
    warnings: &mut Vec<String>,
) -> Vec<ModFolder> {
    let mut folders = Vec::new();
    match extra {
        Ok(Some(path)) => folders.push(ModFolder {
            path,
            exists: true,
            default: false,
            from_env: config.paths.mods_dir.as_os_str().is_empty(),
        }),
        Err(e) => warnings.push(format!("Extra mods folder: {e:#}")),
        Ok(None) => (),
    }
    if !config.paths.larp_exe.as_os_str().is_empty() {
        let default = runner(config).and_then(|dir| {
            let path = dir.join("mods");
            let exists = check_dir(&path)?;
            Ok(ModFolder {
                path,
                exists,
                default: true,
                from_env: false,
            })
        });
        match default {
            Ok(folder) => {
                if folder.exists
                    && let Some(extra) = folders.first_mut()
                    && extra
                        .path
                        .canonicalize()
                        .is_ok_and(|p| folder.path.canonicalize().as_ref().ok() == Some(&p))
                {
                    extra.default = true;
                } else {
                    folders.push(folder);
                }
            }
            Err(e) => warnings.push(format!("Default mods folder: {e:#}")),
        }
    }
    folders
}

fn native_mods(folders: &[ModFolder], warnings: &mut Vec<String>) -> Vec<ModEntry> {
    let mut mods = Vec::new();
    let mut seen = HashSet::new();
    for folder in folders {
        let items = match scan(&folder.path, None) {
            Ok(items) => items,
            Err(e) => {
                warnings.push(format!("{}: {e:#}", folder.path.display()));
                continue;
            }
        };
        // As in apps/larp/src/mods.rs, a shadowed host cannot claim ASIs here.
        let host = !seen.contains("vicehook.dll")
            && items
                .iter()
                .any(|item| item.enabled && item.name.eq_ignore_ascii_case("vicehook.dll"));
        for item in items {
            let kind = native_kind(&item.name).expect("native scan filters file extensions");
            let shadowed = item.enabled && !seen.insert(item.name.to_ascii_lowercase());
            mods.push(ModEntry {
                name: item.name,
                path: item.path,
                folder: folder.path.clone(),
                kind: kind.into(),
                enabled: item.enabled,
                size: item.size,
                conflict: item.conflict,
                shadowed,
                via_vice_hook: host && kind == "asi" && item.enabled && !shadowed,
            });
        }
    }
    mods
}

const PROXY: &str = "xinput1_4.dll";
const PROXY_OFF: &str = "xinput1_4.dll.off";
const PROXY_DISABLED: &str = "xinput1_4.dll.disabled";

fn read_optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "Invalid or oversized {}",
        path.display()
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Oversized {}", path.display());
    Ok(Some(bytes))
}

fn verify_proxy(dir: &Path, path: &Path) -> Result<()> {
    // The Windows installer only tracks names, which outlive a replacement DLL.
    // Identify the actual adapter via its bootstrap export lookup and environment
    // flag (VISE adapters/xinput1_4/proxy.cpp), without executing it.
    let bytes = read_optional(path, 16 * 1024 * 1024)?.context("VISE proxy is missing")?;
    let bootstrap = b"vise_core_bootstrap\0";
    let flag: Vec<u8> = "VISE_XINPUT_NO_BOOTSTRAP\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    ensure!(
        bytes.starts_with(b"MZ")
            && bytes.windows(bootstrap.len()).any(|s| s == bootstrap)
            && bytes.windows(flag.len()).any(|s| s == flag),
        "Cannot verify {} as the VISE proxy. It was left untouched.",
        path.display()
    );
    for (file, schema) in [
        (".vise-install-manifest.json", "vise.installer_manifest.v1"),
        (".vise-manage-manifest.json", "vise.manage-manifest.v1"),
        (".vise-stage-manifest.json", "vise.stage-manifest.v1"),
    ] {
        let Some(json) = read_optional(&dir.join(file), 4 * 1024 * 1024)? else {
            continue;
        };
        let manifest: serde_json::Value =
            serde_json::from_slice(&json).with_context(|| format!("Reading {file}"))?;
        ensure!(
            manifest["schema"] == schema,
            "Unexpected VISE manifest format in {file}"
        );
        if schema == "vise.installer_manifest.v1" {
            let tracked = manifest["installed_files"]
                .as_array()
                .context("Missing VISE installer file list")?;
            ensure!(
                tracked
                    .iter()
                    .any(|p| p.as_str().is_some_and(|p| p.eq_ignore_ascii_case(PROXY))),
                "The VISE installer does not claim this proxy"
            );
            continue;
        }
        let files = manifest["files"]
            .as_array()
            .context("Missing VISE file list")?;
        let expected = files
            .iter()
            .find(|entry| {
                entry["path"]
                    .as_str()
                    .is_some_and(|p| p.eq_ignore_ascii_case(PROXY))
            })
            .and_then(|entry| entry["sha256"].as_str())
            .context("Missing VISE proxy hash")?;
        ensure!(
            expected.eq_ignore_ascii_case(&format!("{:x}", Sha256::digest(&bytes))),
            "VISE proxy differs from {file}"
        );
    }
    Ok(())
}

fn proxy(dir: &Path) -> Result<PathBuf> {
    let mut found = None;
    for name in [PROXY, PROXY_OFF, PROXY_DISABLED] {
        let path = dir.join(name);
        if metadata(&path)?.is_some() {
            ensure!(
                found.is_none(),
                "Multiple xinput1_4 proxies are present. Resolve the conflict first."
            );
            found = Some(path);
        }
    }
    let path = found.context("VISE proxy is missing")?;
    verify_proxy(dir, &path)?;
    Ok(path)
}

fn vise_root(config: &Config) -> Result<Option<&Path>> {
    let dir = runner(config)?;
    Ok(metadata(&dir.join("vise_core.dll"))?
        .filter(|m| m.is_file())
        .map(|_| dir))
}

struct ViseConfig {
    plugins: PathBuf,
    scripts: PathBuf,
    watch: bool,
}

fn relative_dir(root: &Path, value: &str) -> Result<PathBuf> {
    ensure!(
        !value.starts_with(['/', '\\']),
        "Expected a relative VISE folder"
    );
    let mut path = root.to_owned();
    for part in value
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
    {
        ensure!(
            safe_name(part) && !runtime_folder(part) && !part.eq_ignore_ascii_case(".disabled"),
            "Invalid VISE folder: {value}"
        );
        path.push(part);
    }
    ensure!(path != root, "VISE needs a subfolder");
    check_dir(&path)?;
    Ok(path)
}

// Mirror the relevant core_config.cpp keys, BOM, case and inline comment rules.
// An unsafe override must never silently redirect a toggle to the default folder.
fn vise_config(dir: &Path) -> Result<ViseConfig> {
    let bytes = read_optional(&dir.join("vise.ini"), 256 * 1024)?.unwrap_or_default();
    let ini = std::str::from_utf8(&bytes).context("vise.ini is not UTF-8")?;
    ensure!(!ini.contains('\0'), "Invalid NUL in vise.ini");
    let (mut plugins, mut scripts, mut watch) = ("plugins", "scripts", true);
    for raw in ini.trim_start_matches('\u{feff}').lines() {
        let line = raw
            .split([';', '#'])
            .next()
            .unwrap_or_default()
            .trim_ascii();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .context("Expected key = value in vise.ini")?;
        let value = value.trim_ascii();
        match key.trim_ascii().to_ascii_lowercase().as_str() {
            "plugins_dir" => plugins = value,
            "scripts_dir" => scripts = value,
            "enable_luau_watch" => {
                watch = match value.to_ascii_lowercase().as_str() {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => bail!("Invalid enable_luau_watch in vise.ini"),
                }
            }
            _ => (),
        }
    }
    Ok(ViseConfig {
        plugins: relative_dir(dir, plugins)?,
        scripts: relative_dir(dir, scripts)?,
        watch,
    })
}

fn vise(config: &Config, warnings: &mut Vec<String>) -> Result<Option<Vise>> {
    let Some(dir) = vise_root(config)? else {
        return Ok(None);
    };
    let settings = vise_config(dir)?;
    let (enabled, can_toggle) = match proxy(dir) {
        Ok(path) => (path == dir.join(PROXY), true),
        Err(e) => {
            warnings.push(format!("VISE: {e:#}"));
            (false, false)
        }
    };
    let mut read = |folder: &Path, ext| match scan(folder, Some(ext)) {
        Ok(mut items) => {
            items.sort_by_key(|item| item.name.to_ascii_lowercase());
            items
        }
        Err(e) => {
            warnings.push(format!("{}: {e:#}", folder.display()));
            Vec::new()
        }
    };
    Ok(Some(Vise {
        dir: dir.to_owned(),
        enabled,
        can_toggle,
        watch: settings.watch,
        plugins: read(&settings.plugins, "asi"),
        scripts: read(&settings.scripts, "luau"),
        plugins_dir: settings.plugins,
        scripts_dir: settings.scripts,
    }))
}

pub fn list(config: &Config) -> ModList {
    let mut warnings = Vec::new();
    let folders = native_folders(config, extra_dir(config), &mut warnings);
    let mods = native_mods(&folders, &mut warnings);
    let vise = if runner(config).is_ok() {
        vise(config, &mut warnings).unwrap_or_else(|e| {
            warnings.push(format!("VISE: {e:#}"));
            None
        })
    } else {
        None
    };
    let conflicts = collect_conflicts(&mods, vise.as_ref());
    ModList {
        folders,
        mods,
        vise,
        warnings,
        conflicts,
        no_mods: env::var("LARP_NO_MODS").is_ok_and(|s| s.trim() == "1"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConflictSource {
    Native,
    VisePlugin,
    ViseScript,
}

struct ConflictEntry {
    name: String,
    source: ConflictSource,
    enabled: bool,
    same_folder_conflict: bool,
    location: String,
}

fn collect_conflicts(mods: &[ModEntry], vise: Option<&Vise>) -> Vec<ModConflict> {
    let mut grouped: HashMap<String, Vec<ConflictEntry>> = HashMap::new();
    for entry in mods {
        grouped
            .entry(entry.name.to_ascii_lowercase())
            .or_default()
            .push(ConflictEntry {
                name: entry.name.clone(),
                source: ConflictSource::Native,
                enabled: entry.enabled,
                same_folder_conflict: entry.conflict,
                location: entry.path.display().to_string(),
            });
    }
    if let Some(vise) = vise {
        for plugin in &vise.plugins {
            grouped
                .entry(plugin.name.to_ascii_lowercase())
                .or_default()
                .push(ConflictEntry {
                    name: plugin.name.clone(),
                    source: ConflictSource::VisePlugin,
                    enabled: plugin.enabled,
                    same_folder_conflict: plugin.conflict,
                    location: plugin.path.display().to_string(),
                });
        }
        for script in &vise.scripts {
            grouped
                .entry(script.name.to_ascii_lowercase())
                .or_default()
                .push(ConflictEntry {
                    name: script.name.clone(),
                    source: ConflictSource::ViseScript,
                    enabled: script.enabled,
                    same_folder_conflict: script.conflict,
                    location: script.path.display().to_string(),
                });
        }
    }

    let mut conflicts = Vec::new();
    for entries in grouped.into_values() {
        let enabled_count = entries.iter().filter(|e| e.enabled).count();
        let active: Vec<&ConflictEntry> = entries
            .iter()
            .filter(|e| e.same_folder_conflict || (enabled_count >= 2 && e.enabled))
            .collect();
        if active.len() < 2 {
            continue;
        }
        let has_native = active.iter().any(|e| e.source == ConflictSource::Native);
        let has_vise_plugin = active
            .iter()
            .any(|e| e.source == ConflictSource::VisePlugin);
        let has_vise_script = active
            .iter()
            .any(|e| e.source == ConflictSource::ViseScript);
        let kind = match (has_native, has_vise_plugin, has_vise_script) {
            (true, true, _) => "native+vise",
            (true, false, _) => "native",
            (false, true, _) => "vise-plugin",
            (false, false, true) => "vise-script",
            (false, false, false) => continue,
        };
        let mut seen_locs = HashSet::new();
        let mut locations = Vec::new();
        for item in &active {
            if seen_locs.insert(item.location.to_ascii_lowercase()) {
                locations.push(item.location.clone());
            }
        }
        conflicts.push(ModConflict {
            file_name: active[0].name.clone(),
            kind: kind.into(),
            locations,
        });
    }
    conflicts.sort_by(|a, b| {
        a.file_name
            .to_ascii_lowercase()
            .cmp(&b.file_name.to_ascii_lowercase())
            .then_with(|| a.kind.cmp(&b.kind))
    });
    conflicts
}

fn create_dir(dir: &Path) -> Result<()> {
    if check_dir(dir)? {
        return Ok(());
    }
    // A nested directory from vise.ini must not cause unbounded recursion.
    let ancestors: Vec<_> = dir.ancestors().collect();
    for path in ancestors.into_iter().rev() {
        if metadata(path)?.is_none() {
            fs::create_dir(path).with_context(|| format!("Creating {}", path.display()))?;
        }
    }
    ensure!(
        check_dir(dir)?,
        "Folder disappeared. Refresh and try again."
    );
    Ok(())
}

pub fn open_target(config: &Config, kind: &str) -> Result<PathBuf> {
    let dir = match kind {
        "default" => runner(config)?.join("mods"),
        "extra" => return extra_dir(config)?.context("No extra mods folder selected"),
        "plugins" | "scripts" => {
            let settings = vise_config(vise_root(config)?.context("VISE is not installed")?)?;
            if kind == "plugins" {
                settings.plugins
            } else {
                settings.scripts
            }
        }
        _ => bail!("Unknown mods folder"),
    };
    create_dir(&dir)?;
    Ok(dir)
}

// std::fs::rename can overwrite a destination created between the check and the
// move. Use the OS's no-replace operation even under the launcher's command lock.
#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both buffers are live and NUL-terminated. Zero flags disallow
    // replacement and cross-volume copies.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    unsafe extern "C" {
        fn renameat2(
            old_fd: i32,
            old: *const std::ffi::c_char,
            new_fd: i32,
            new: *const std::ffi::c_char,
            flags: u32,
        ) -> i32;
    }
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: live C strings, AT_FDCWD and RENAME_NOREPLACE.
    if unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn rename_new(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    for path in [from, to] {
        ensure!(
            check_dir(path.parent().context("Missing parent folder")?)?,
            "Folder disappeared. Refresh and try again."
        );
    }
    ensure!(
        metadata(from)?.is_some_and(|m| m.is_file()),
        "File disappeared. Refresh and try again."
    );
    ensure!(metadata(to)?.is_none(), "{} already exists", to.display());
    rename_new(from, to).with_context(|| {
        format!(
            "Moving {} to {}. Close the game and refresh.",
            from.display(),
            to.display()
        )
    })
}

pub fn set_enabled(config: &Config, path: &Path, enabled: bool) -> Result<PathBuf> {
    let folders = native_folders(config, extra_dir(config), &mut Vec::new());
    let folder = folders
        .iter()
        .find(|f| Some(f.path.as_path()) == path.parent())
        .context("Not in a managed mods folder")?;
    let item = scan(&folder.path, None)?
        .into_iter()
        .find(|i| i.path == path)
        .context("Mod no longer listed. Refresh and try again.")?;
    ensure!(
        !item.conflict,
        "Multiple copies of this mod exist in the same folder"
    );
    ensure!(
        item.enabled != enabled,
        "Mod state changed. Refresh and try again."
    );
    let target = if enabled {
        folder.path.join(item.name)
    } else {
        folder.path.join(format!("{}.disabled", item.name))
    };
    move_file(&item.path, &target)?;
    Ok(target)
}

pub fn set_vise_enabled(config: &Config, enabled: bool) -> Result<()> {
    let dir = vise_root(config)?.context("VISE is not installed")?;
    let source = proxy(dir)?;
    let target = dir.join(if enabled { PROXY } else { PROXY_OFF });
    ensure!(
        (source == dir.join(PROXY)) != enabled,
        "VISE state changed. Refresh and try again."
    );
    move_file(&source, &target)
}

pub fn set_vise_item_enabled(config: &Config, kind: &str, name: &str, enabled: bool) -> Result<()> {
    let settings = vise_config(vise_root(config)?.context("VISE is not installed")?)?;
    let (folder, ext) = match kind {
        "plugin" => (settings.plugins, "asi"),
        "script" => (settings.scripts, "luau"),
        _ => bail!("Unknown VISE item kind"),
    };
    ensure!(
        safe_name(name) && ext_is(name, ext),
        "Invalid VISE {kind} name"
    );
    let item = scan(&folder, Some(ext))?
        .into_iter()
        .find(|i| i.name == name)
        .context("VISE item no longer listed. Refresh and try again.")?;
    ensure!(!item.conflict, "Multiple copies of this VISE item exist");
    ensure!(
        item.enabled != enabled,
        "VISE item state changed. Refresh and try again."
    );
    let target = if enabled {
        folder.join(name)
    } else {
        let disabled = folder.join(".disabled");
        create_dir(&disabled)?;
        disabled.join(name)
    };
    move_file(&item.path, &target)
}

fn is_dangerous_executable(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "exe"
                    | "bat"
                    | "cmd"
                    | "ps1"
                    | "vbs"
                    | "vbe"
                    | "msi"
                    | "msp"
                    | "com"
                    | "scr"
                    | "pif"
                    | "reg"
                    | "wsf"
                    | "wsh"
                    | "hta"
                    | "lnk"
            )
        })
}

fn validate_zip_entry_path(raw: &str, enclosed_ok: bool) -> Result<Vec<&str>> {
    ensure!(
        !raw.is_empty() && !raw.contains('\0'),
        "ZIP archive contains an invalid entry name"
    );
    ensure!(
        !raw.starts_with(['/', '\\']),
        "ZIP archive contains an absolute path: {raw}"
    );
    ensure!(
        !raw.contains(':'),
        "ZIP archive contains an unsafe path: {raw}"
    );
    let mut parts = Vec::new();
    for segment in raw.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        ensure!(
            segment != "..",
            "ZIP archive contains path traversal: {raw}"
        );
        ensure!(
            safe_name(segment),
            "ZIP archive contains an unsafe path component: {raw}"
        );
        parts.push(segment);
    }
    ensure!(enclosed_ok, "ZIP archive contains an unsafe path: {raw}");
    Ok(parts)
}

fn zip_has_dir_segment(components: &[&str], target: &str) -> bool {
    components
        .get(..components.len().saturating_sub(1))
        .is_some_and(|parents| parents.iter().any(|seg| seg.eq_ignore_ascii_case(target)))
}

fn resolve_install_target(config: &Config) -> Result<PathBuf> {
    if let Some(extra) = extra_dir(config)? {
        return Ok(extra);
    }
    let dir = runner(config)?.join("mods");
    check_dir(&dir)?;
    Ok(dir)
}

struct StagedModFile {
    dest_dir: PathBuf,
    file_name: String,
    bytes: Vec<u8>,
}

/// Safely installs mod files (`.asi`, `.dll`, VISE `.luau`, or `.zip` archives)
/// into the active mods directory (and VISE `plugins/` or `scripts/` when VISE is
/// installed). Strictly rejects dangerous executables, runtime files, symlinks,
/// and ZIP path traversal before writing any files to disk.
pub fn install_mod_files(config: &Config, sources: &[PathBuf]) -> Result<ModInstallReport> {
    ensure!(
        !sources.is_empty(),
        "Select at least one mod file or .zip archive to install."
    );
    let target_dir = resolve_install_target(config)?;
    let vise_cfg = vise_root(config)
        .ok()
        .flatten()
        .and_then(|dir| vise_config(dir).ok());

    let mut staged: Vec<StagedModFile> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut planned: HashSet<(PathBuf, String)> = HashSet::new();

    for source in sources {
        let meta = metadata(source)?
            .with_context(|| format!("Source file not found: {}", source.display()))?;
        ensure!(
            meta.is_file(),
            "Only files and .zip archives can be installed: {}",
            source.display()
        );
        let file_name = source
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid source file name")?;
        ensure!(safe_name(file_name), "Unsafe file name: {file_name}");
        ensure!(
            !is_dangerous_executable(file_name),
            "Refusing to install disallowed executable file: {file_name}"
        );
        ensure!(
            !runtime_file(file_name),
            "Refusing to install runtime or system file: {file_name}"
        );

        if ext_is(file_name, "zip") {
            ensure!(
                meta.len() <= MAX_MOD_ARCHIVE_BYTES,
                "ZIP archive exceeds size limit: {file_name}"
            );
            let file = fs::File::open(source)
                .with_context(|| format!("Opening {}", source.display()))?;
            let mut archive = ZipArchive::new(file)
                .with_context(|| format!("Reading ZIP archive: {file_name}"))?;
            ensure!(
                archive.len() <= MAX_MOD_ARCHIVE_ENTRIES,
                "ZIP archive contains too many entries ({})",
                archive.len()
            );
            let mut remaining = MAX_MOD_ARCHIVE_BYTES;
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i).context("Reading ZIP entry")?;
                let raw_name = entry.name().to_owned();
                let is_unix_symlink = entry
                    .unix_mode()
                    .is_some_and(|mode| (mode & 0o170000) == 0o120000);
                ensure!(
                    !entry.is_symlink() && !is_unix_symlink,
                    "ZIP archive contains a symbolic link: {raw_name}"
                );
                let parts = validate_zip_entry_path(&raw_name, entry.enclosed_name().is_some())?;
                if entry.is_dir() {
                    continue;
                }
                let entry_file_name = *parts
                    .last()
                    .with_context(|| format!("Invalid ZIP entry path: {raw_name}"))?;
                ensure!(
                    !is_dangerous_executable(entry_file_name),
                    "ZIP archive contains a disallowed executable file: {entry_file_name}"
                );
                ensure!(
                    !runtime_file(entry_file_name),
                    "ZIP archive contains a disallowed runtime file: {entry_file_name}"
                );
                if parts.iter().any(|p| p.eq_ignore_ascii_case("__MACOSX"))
                    || entry_file_name.starts_with("._")
                {
                    skipped.push(raw_name);
                    continue;
                }
                let dest_dir = if ext_is(entry_file_name, "luau") {
                    if let Some(ref vc) = vise_cfg {
                        vc.scripts.clone()
                    } else {
                        skipped.push(raw_name);
                        continue;
                    }
                } else if ext_is(entry_file_name, "asi") {
                    if let Some(ref vc) = vise_cfg
                        && zip_has_dir_segment(&parts, "plugins")
                    {
                        vc.plugins.clone()
                    } else {
                        target_dir.clone()
                    }
                } else if ext_is(entry_file_name, "dll") {
                    target_dir.clone()
                } else {
                    skipped.push(raw_name);
                    continue;
                };

                let cap = MAX_MOD_FILE_BYTES.min(remaining);
                ensure!(
                    entry.size() <= cap,
                    "ZIP entry exceeds size limit: {raw_name}"
                );
                let mut bytes = Vec::with_capacity(entry.size().min(cap) as usize);
                entry
                    .by_ref()
                    .take(cap + 1)
                    .read_to_end(&mut bytes)
                    .with_context(|| format!("Extracting {raw_name}"))?;
                ensure!(
                    bytes.len() as u64 <= cap,
                    "ZIP entry exceeded size limit: {raw_name}"
                );
                remaining -= bytes.len() as u64;

                let key = (dest_dir.clone(), entry_file_name.to_ascii_lowercase());
                ensure!(
                    planned.insert(key),
                    "Duplicate mod file in selection: {entry_file_name}"
                );
                staged.push(StagedModFile {
                    dest_dir,
                    file_name: entry_file_name.to_owned(),
                    bytes,
                });
            }
            continue;
        }

        let dest_dir = if native_kind(file_name).is_some() {
            target_dir.clone()
        } else if ext_is(file_name, "luau") {
            if let Some(ref vc) = vise_cfg {
                vc.scripts.clone()
            } else {
                skipped.push(file_name.to_owned());
                continue;
            }
        } else {
            skipped.push(file_name.to_owned());
            continue;
        };

        let dest_candidate = dest_dir.join(file_name);
        if dest_candidate.exists()
            && let (Ok(src_canon), Ok(dst_canon)) =
                (source.canonicalize(), dest_candidate.canonicalize())
            && src_canon == dst_canon
        {
            skipped.push(file_name.to_owned());
            continue;
        }

        let bytes = read_optional(source, MAX_MOD_FILE_BYTES)?
            .with_context(|| format!("Source file not found: {}", source.display()))?;
        let key = (dest_dir.clone(), file_name.to_ascii_lowercase());
        ensure!(
            planned.insert(key),
            "Duplicate mod file in selection: {file_name}"
        );
        staged.push(StagedModFile {
            dest_dir,
            file_name: file_name.to_owned(),
            bytes,
        });
    }

    let mut installed = Vec::new();
    let mut overwritten = Vec::new();
    for item in staged {
        create_dir(&item.dest_dir)?;
        let dest = item.dest_dir.join(&item.file_name);
        let existed = match metadata(&dest)? {
            Some(meta) => {
                ensure!(
                    meta.is_file(),
                    "Cannot overwrite non-file destination: {}",
                    dest.display()
                );
                true
            }
            None => false,
        };
        atomic_write(&dest, &item.bytes)?;
        if existed {
            overwritten.push(item.file_name);
        } else {
            installed.push(item.file_name);
        }
    }

    Ok(ModInstallReport {
        installed,
        overwritten,
        skipped,
        target_dir,
    })
}

fn builtin_mod_profiles() -> Vec<ModProfile> {
    vec![
        ModProfile {
            id: VANILLA_PROFILE_ID.into(),
            name: "Vanilla — All Mods Off".into(),
            builtin: true,
            disable_native_mods: true,
            vise_enabled: false,
            disabled_mods: Vec::new(),
            disabled_vise_plugins: Vec::new(),
            disabled_vise_scripts: Vec::new(),
        },
        ModProfile {
            id: COOP_SAFE_PROFILE_ID.into(),
            name: "Co-op Safe".into(),
            builtin: true,
            disable_native_mods: true,
            vise_enabled: false,
            disabled_mods: Vec::new(),
            disabled_vise_plugins: Vec::new(),
            disabled_vise_scripts: Vec::new(),
        },
    ]
}

fn is_builtin_mod_profile(id: &str) -> bool {
    matches!(id, VANILLA_PROFILE_ID | COOP_SAFE_PROFILE_ID)
}

fn mod_profiles_path(base: &Path) -> PathBuf {
    base.join("mod-profiles.json")
}

fn load_custom_mod_profiles(base: &Path) -> Result<Vec<ModProfile>> {
    let path = mod_profiles_path(base);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("Reading {}", path.display())),
    };
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let stored: StoredModProfiles =
        serde_json::from_slice(json).with_context(|| format!("Parsing {}", path.display()))?;
    Ok(stored
        .profiles
        .into_iter()
        .filter(|p| {
            !p.builtin
                && !is_builtin_mod_profile(&p.id)
                && !p.id.trim().is_empty()
                && !p.name.trim().is_empty()
        })
        .collect())
}

fn save_custom_mod_profiles(base: &Path, custom: &[ModProfile]) -> Result<()> {
    let payload = StoredModProfiles {
        profiles: custom.to_vec(),
    };
    let mut bytes = serde_json::to_vec_pretty(&payload)?;
    bytes.push(b'\n');
    atomic_write(&mod_profiles_path(base), &bytes)
}

fn validate_mod_profile_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    ensure!(!name.is_empty(), "Enter a mod profile name.");
    ensure!(
        name.chars().count() <= MAX_MOD_PROFILE_NAME_CHARS,
        "Mod profile name must be at most {MAX_MOD_PROFILE_NAME_CHARS} characters."
    );
    ensure!(
        !name.chars().any(char::is_control),
        "Mod profile name contains invalid control characters."
    );
    Ok(name.to_owned())
}

fn make_unique_mod_profile_id(name: &str, existing: &[ModProfile]) -> String {
    let mut slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() {
        "custom".to_owned()
    } else {
        format!("custom-{slug}")
    };
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while existing.iter().any(|p| p.id == candidate) || is_builtin_mod_profile(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

fn sorted_unique_names(iter: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for name in iter {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(name);
        }
    }
    out.sort_by_key(|s| s.to_ascii_lowercase());
    out
}

pub fn list_mod_profiles(base: &Path) -> Vec<ModProfile> {
    let mut all = builtin_mod_profiles();
    if let Ok(custom) = load_custom_mod_profiles(base) {
        all.extend(custom);
    }
    all
}

pub fn save_mod_profile(base: &Path, config: &Config, name: &str) -> Result<Vec<ModProfile>> {
    let name = validate_mod_profile_name(name)?;
    let mut custom = load_custom_mod_profiles(base)?;
    let builtins = builtin_mod_profiles();
    ensure!(
        !builtins
            .iter()
            .chain(custom.iter())
            .any(|p| p.name.eq_ignore_ascii_case(&name)),
        "A mod profile named '{name}' already exists."
    );
    let mut existing = builtins;
    existing.extend(custom.iter().cloned());
    let id = make_unique_mod_profile_id(&name, &existing);

    let current = list(config);
    let disabled_mods = sorted_unique_names(
        current
            .mods
            .iter()
            .filter(|m| !m.enabled)
            .map(|m| m.name.clone()),
    );
    let (vise_enabled, disabled_vise_plugins, disabled_vise_scripts) = match current.vise {
        Some(ref vise) => (
            vise.enabled,
            sorted_unique_names(
                vise.plugins
                    .iter()
                    .filter(|p| !p.enabled)
                    .map(|p| p.name.clone()),
            ),
            sorted_unique_names(
                vise.scripts
                    .iter()
                    .filter(|s| !s.enabled)
                    .map(|s| s.name.clone()),
            ),
        ),
        None => (false, Vec::new(), Vec::new()),
    };

    custom.push(ModProfile {
        id,
        name,
        builtin: false,
        disable_native_mods: config.launch.disable_native_mods,
        vise_enabled,
        disabled_mods,
        disabled_vise_plugins,
        disabled_vise_scripts,
    });
    save_custom_mod_profiles(base, &custom)?;
    Ok(list_mod_profiles(base))
}

pub fn apply_mod_profile(
    base: &Path,
    config: &mut Config,
    id: &str,
) -> Result<ModProfileApplyResult> {
    let profile = list_mod_profiles(base)
        .into_iter()
        .find(|p| p.id == id)
        .with_context(|| format!("Mod profile '{id}' was not found."))?;

    let mut changed_count = 0usize;
    if config.launch.disable_native_mods != profile.disable_native_mods {
        config.launch.disable_native_mods = profile.disable_native_mods;
        changed_count += 1;
    }

    let current = list(config);
    if profile.builtin {
        if let Some(vise) = current.vise
            && vise.can_toggle
            && vise.enabled != profile.vise_enabled
        {
            set_vise_enabled(config, profile.vise_enabled)?;
            changed_count += 1;
        }
    } else {
        let disabled_mods: HashSet<String> = profile
            .disabled_mods
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        for entry in &current.mods {
            if entry.conflict {
                continue;
            }
            let want_enabled = !disabled_mods.contains(&entry.name.to_ascii_lowercase());
            if entry.enabled != want_enabled {
                set_enabled(config, &entry.path, want_enabled)?;
                changed_count += 1;
            }
        }
        if let Some(vise) = current.vise {
            if vise.can_toggle && vise.enabled != profile.vise_enabled {
                set_vise_enabled(config, profile.vise_enabled)?;
                changed_count += 1;
            }
            let disabled_plugins: HashSet<String> = profile
                .disabled_vise_plugins
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            for plugin in &vise.plugins {
                if plugin.conflict {
                    continue;
                }
                let want_enabled = !disabled_plugins.contains(&plugin.name.to_ascii_lowercase());
                if plugin.enabled != want_enabled {
                    set_vise_item_enabled(config, "plugin", &plugin.name, want_enabled)?;
                    changed_count += 1;
                }
            }
            let disabled_scripts: HashSet<String> = profile
                .disabled_vise_scripts
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            for script in &vise.scripts {
                if script.conflict {
                    continue;
                }
                let want_enabled = !disabled_scripts.contains(&script.name.to_ascii_lowercase());
                if script.enabled != want_enabled {
                    set_vise_item_enabled(config, "script", &script.name, want_enabled)?;
                    changed_count += 1;
                }
            }
        }
    }

    Ok(ModProfileApplyResult {
        profile_name: profile.name,
        disable_native_mods: config.launch.disable_native_mods,
        changed_count,
    })
}

pub fn delete_mod_profile(base: &Path, id: &str) -> Result<Vec<ModProfile>> {
    ensure!(
        !is_builtin_mod_profile(id),
        "Built-in mod profiles cannot be deleted."
    );
    let mut custom = load_custom_mod_profiles(base)?;
    let before = custom.len();
    custom.retain(|p| p.id != id);
    ensure!(
        custom.len() < before,
        "Mod profile '{id}' was not found."
    );
    save_custom_mod_profiles(base, &custom)?;
    Ok(list_mod_profiles(base))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        config: Config,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("runner");
            let mut config = Config::default();
            config.paths.larp_exe = root.join("vodka.exe");
            config.paths.mods_dir = temp.path().join("user mods");
            config.paths.game_dir = temp.path().join("game");
            for dir in [&root, &config.paths.mods_dir, &config.paths.game_dir] {
                fs::create_dir(dir).unwrap();
            }
            fs::write(&config.paths.larp_exe, []).unwrap();
            Self {
                _temp: temp,
                root,
                config,
            }
        }

        fn install_vise(&self) {
            fs::write(self.root.join("vise_core.dll"), []).unwrap();
            let mut proxy = b"MZ...vise_core_bootstrap\0".to_vec();
            proxy.extend(
                "VISE_XINPUT_NO_BOOTSTRAP\0"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            );
            fs::write(self.root.join(PROXY), proxy).unwrap();
        }
    }

    #[test]
    fn selecting_the_title_as_runner_cannot_create_its_mods_folder() -> Result<()> {
        let mut f = Fixture::new();
        let game = &f.config.paths.game_dir;
        f.config.paths.larp_exe = game.join(crate::config::GAME_EXE);
        fs::write(&f.config.paths.larp_exe, [])?;
        assert!(open_target(&f.config, "default").is_err());
        assert!(!game.join("mods").exists());
        f.config.paths.larp_exe = game.join("portable.exe");
        fs::write(&f.config.paths.larp_exe, [])?;
        assert_eq!(open_target(&f.config, "default")?, game.join("mods"));
        Ok(())
    }

    #[test]
    fn search_order_shadows_only_active_files_and_routes_asi_to_local_host() -> Result<()> {
        let f = Fixture::new();
        let c = &f.config;
        let extra = open_target(c, "extra")?;
        let default = open_target(c, "default")?;
        for file in [
            "first.ASI",
            "ViceHook.dll",
            "other.dll.disabled",
            "readme.txt",
        ] {
            fs::write(extra.join(file), b"test")?;
        }
        for file in ["FIRST.asi", "other.dll", "vicehook.DLL", "second.asi"] {
            fs::write(default.join(file), [])?;
        }
        let state = list(c);
        assert!(state.warnings.is_empty(), "{:?}", state.warnings);
        assert_eq!(state.folders[0].path, extra);
        assert_eq!(state.folders[1].path, default);
        assert_eq!(state.mods.len(), 7);
        let get = |name| state.mods.iter().find(|m| m.name == name).unwrap();
        assert!(get("first.ASI").via_vice_hook);
        assert!(get("FIRST.asi").shadowed);
        assert!(get("vicehook.DLL").shadowed);
        assert!(!get("second.asi").via_vice_hook);
        assert!(
            !state
                .mods
                .iter()
                .any(|m| m.name == "other.dll" && m.shadowed)
        );
        let json = serde_json::to_value(state)?;
        assert!(json["noMods"].is_boolean() && json["folders"][0]["fromEnv"].is_boolean());
        assert!(json["mods"][0]["viaViceHook"].is_boolean());
        Ok(())
    }

    #[test]
    fn environment_fallback_selection_precedence_and_default_deduplication() -> Result<()> {
        let mut f = Fixture::new();
        let c = &mut f.config;
        let default = open_target(c, "default")?;
        assert_eq!(
            resolve_extra(c, Some(f.root.clone()))?,
            Some(c.paths.mods_dir.clone())
        );
        c.paths.mods_dir.clear();
        assert_eq!(resolve_extra(c, None)?, None);
        assert!(resolve_extra(c, Some(f.root)).is_err());
        let dirs = native_folders(c, resolve_extra(c, Some(default)), &mut Vec::new());
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].from_env && dirs[0].default);
        Ok(())
    }

    #[test]
    fn extra_folder_revalidated_on_launch_and_toggle() -> Result<()> {
        let mut f = Fixture::new();
        let c = &mut f.config;
        let extra = c.paths.mods_dir.clone();
        let file = extra.join("user.dll");
        fs::write(&file, b"keep")?;
        assert_eq!(extra_dir(c)?, Some(extra.clone()));
        for marker in [
            "another.exe",
            "SDL3.dll",
            "nvngx_dlss.dll",
            "xinput1_4.dll.off",
        ] {
            let dir = extra.join(marker.replace('.', "_"));
            fs::create_dir(&dir)?;
            fs::write(dir.join(marker), [])?;
            assert!(validate_extra_dir(c, &dir).is_err());
        }
        c.paths.data_dir = extra.join("data");
        for dir in [
            f.root.clone(),
            c.paths.game_dir.clone(),
            c.paths.game_dir.join("bin"),
            f.root.join("plugins"),
            extra.join("D3D12"),
            extra.join("Windows").join("System32"),
            extra.join("streamline"),
            c.paths.data_dir.clone(),
        ] {
            fs::create_dir_all(&dir)?;
            assert!(validate_extra_dir(c, &dir).is_err(), "{}", dir.display());
        }
        for path in [
            extra.join("missing"),
            extra.join(".."),
            file.clone(),
            PathBuf::from("relative"),
        ] {
            assert!(validate_extra_dir(c, &path).is_err());
        }
        fs::write(extra.join("new.exe"), [])?;
        assert!(extra_dir(c).is_err());
        assert!(open_target(c, "extra").is_err());
        assert!(set_enabled(c, &file, false).is_err());
        assert!(!list(c).warnings.is_empty());
        assert_eq!(fs::read(file)?, b"keep");
        Ok(())
    }

    #[test]
    fn native_roundtrip_refuses_stale_paths_and_never_overwrites() -> Result<()> {
        let f = Fixture::new();
        let c = &f.config;
        let default = f.root.join("mods");
        assert!(!list(c).folders[1].exists && !default.exists());
        assert_eq!(open_target(c, "default")?, default);
        let live = default.join("Example.ASI");
        let parked = default.join("Example.ASI.disabled");
        fs::write(&live, b"one")?;
        assert!(set_enabled(c, &live, true).is_err());
        assert_eq!(set_enabled(c, &live, false)?, parked);
        assert!(set_enabled(c, &live, false).is_err());
        assert_eq!(set_enabled(c, &parked, true)?, live);
        fs::write(&parked, b"two")?;
        assert!(list(c).mods.iter().all(|m| m.conflict));
        assert!(set_enabled(c, &parked, true).is_err());
        assert!(set_enabled(c, &live, false).is_err());
        assert!(rename_new(&live, &parked).is_err());
        assert_eq!(fs::read(&live)?, b"one");
        assert_eq!(fs::read(&parked)?, b"two");
        fs::write(f.root.join("outside.dll"), b"outside")?;
        assert!(set_enabled(c, &default.join("../outside.dll"), false).is_err());
        assert!(set_enabled(c, &f.root.join("outside.dll"), false).is_err());
        assert!(open_target(c, "../").is_err());
        Ok(())
    }

    #[test]
    fn vise_custom_directories_off_suffix_and_disabled_folder() -> Result<()> {
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let ini = "\u{feff}[VISE]\r\nPLUGINS_DIR = user\\addons ; other\r\nscripts_dir=user/code # other\nenable_luau_watch=FALSE\n[luau]\nmax_scripts=20\n";
        fs::write(f.root.join("vise.ini"), ini)?;
        let plugins = open_target(c, "plugins")?;
        let scripts = open_target(c, "scripts")?;
        assert_eq!(plugins, f.root.join("user/addons"));
        assert_eq!(scripts, f.root.join("user/code"));
        fs::write(plugins.join("vise-mnk.asi.off"), b"plugin")?;
        fs::write(scripts.join("example.luau.off"), b"script")?;
        fs::create_dir(scripts.join("lib"))?;
        fs::write(scripts.join("lib/ignored.luau"), [])?;
        let state = list(c).vise.unwrap();
        assert!(!state.watch && state.can_toggle && state.enabled);
        assert_eq!(state.scripts.len(), 1);
        assert!(!state.plugins[0].enabled && !state.scripts[0].enabled);
        for (kind, dir, name) in [
            ("plugin", plugins, "vise-mnk.asi"),
            ("script", scripts, "example.luau"),
        ] {
            set_vise_item_enabled(c, kind, name, true)?;
            assert!(dir.join(name).is_file());
            assert!(set_vise_item_enabled(c, kind, name, true).is_err());
            set_vise_item_enabled(c, kind, name, false)?;
            assert!(dir.join(".disabled").join(name).is_file());
            set_vise_item_enabled(c, kind, name, true)?;
        }
        assert_eq!(fs::read_to_string(f.root.join("vise.ini"))?, ini);
        Ok(())
    }

    #[test]
    fn vise_refuses_collisions_unsafe_names_and_unsafe_ini() -> Result<()> {
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let plugins = open_target(c, "plugins")?;
        fs::create_dir(plugins.join(".disabled"))?;
        fs::write(plugins.join("example.asi.off"), b"one")?;
        fs::write(plugins.join(".disabled/example.asi"), b"two")?;
        assert!(
            list(c)
                .vise
                .unwrap()
                .plugins
                .iter()
                .all(|item| item.conflict)
        );
        for name in [
            "example.asi",
            "..\\bad.asi",
            "../bad.asi",
            "C:bad.asi",
            "x:stream.asi",
            "CON.asi",
            "x.luau",
        ] {
            assert!(set_vise_item_enabled(c, "plugin", name, true).is_err());
        }
        for value in [
            "../escape",
            "folder\\..\\escape",
            "D:\\other",
            "\\\\server\\share",
            "data:stream",
            "D3D12",
            ".",
            "bad. ",
            "",
        ] {
            fs::write(f.root.join("vise.ini"), format!("plugins_dir={value}"))?;
            assert!(open_target(c, "plugins").is_err(), "accepted {value}");
            assert!(list(c).vise.is_none());
        }
        assert_eq!(fs::read(plugins.join("example.asi.off"))?, b"one");
        assert_eq!(fs::read(plugins.join(".disabled/example.asi"))?, b"two");
        Ok(())
    }

    #[test]
    fn vise_checks_proxy_itself_even_after_listing() -> Result<()> {
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let live = f.root.join(PROXY);
        let parked = f.root.join(PROXY_OFF);
        let original = fs::read(&live)?;
        fs::write(
            f.root.join(".vise-install-manifest.json"),
            serde_json::to_vec(
                &serde_json::json!({"schema": "vise.installer_manifest.v1", "installed_files": [PROXY, "vise_core.dll"]}),
            )?,
        )?;
        set_vise_enabled(c, false)?;
        assert_eq!(fs::read(&parked)?, original);
        assert!(set_vise_enabled(c, false).is_err());
        set_vise_enabled(c, true)?;
        assert!(list(c).vise.unwrap().can_toggle);
        fs::write(&live, b"MZ foreign xinput1_4")?;
        assert!(set_vise_enabled(c, false).is_err());
        assert!(!list(c).vise.unwrap().can_toggle);
        assert_eq!(fs::read(&live)?, b"MZ foreign xinput1_4");
        fs::write(&live, &original)?;
        fs::write(&parked, b"other")?;
        assert!(set_vise_enabled(c, true).is_err());
        assert!(set_vise_enabled(c, false).is_err());
        assert_eq!(fs::read(&live)?, original);
        assert_eq!(fs::read(&parked)?, b"other");
        Ok(())
    }

    #[test]
    fn native_and_vise_parked_suffixes_are_recoverable() -> Result<()> {
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let parked = c.paths.mods_dir.join("local.dll.OFF");
        fs::write(&parked, b"local")?;
        let live = set_enabled(c, &parked, true)?;
        assert_eq!(live, c.paths.mods_dir.join("local.dll"));
        assert_eq!(fs::read(live)?, b"local");
        let scripts = open_target(c, "scripts")?;
        fs::write(scripts.join("startup.luau.disabled"), b"script")?;
        set_vise_item_enabled(c, "script", "startup.luau", true)?;
        assert_eq!(fs::read(scripts.join("startup.luau"))?, b"script");
        rename_new(&f.root.join(PROXY), &f.root.join(PROXY_DISABLED))?;
        let state = list(c).vise.unwrap();
        assert!(state.watch && state.can_toggle && !state.enabled);
        set_vise_enabled(c, true)?;
        assert!(f.root.join(PROXY).is_file());
        Ok(())
    }

    #[test]
    fn proxy_manifest_must_match_the_current_file() -> Result<()> {
        let f = Fixture::new();
        f.install_vise();
        let live = f.root.join(PROXY);
        let digest = format!("{:x}", Sha256::digest(fs::read(&live)?));
        let manifest = serde_json::json!({"schema": "vise.manage-manifest.v1", "files": [{"path": PROXY, "sha256": digest}]});
        fs::write(
            f.root.join(".vise-manage-manifest.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        assert!(list(&f.config).vise.unwrap().can_toggle);
        let mut bytes = fs::read(&live)?;
        bytes.push(1);
        fs::write(&live, bytes)?;
        assert!(set_vise_enabled(&f.config, false).is_err());
        assert!(live.exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn rejects_reparse_points_for_both_files_and_directories() {
        for attrs in [0x10, 0x20, 0x21, 0x12] {
            assert!(!is_reparse_point(attrs));
            assert!(is_reparse_point(attrs | 0x400));
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_folders_and_files_are_never_followed() -> Result<()> {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let outside = &c.paths.game_dir;
        let file = outside.join("foreign.asi");
        fs::write(&file, b"keep")?;
        symlink(outside, f.root.join("mods"))?;
        assert!(open_target(c, "default").is_err());
        assert!(set_enabled(c, &f.root.join("mods/foreign.asi"), false).is_err());
        symlink(&file, c.paths.mods_dir.join("alias.asi"))?;
        assert!(extra_dir(c).is_err());
        let plugins = open_target(c, "plugins")?;
        symlink(outside, plugins.join(".disabled"))?;
        assert!(set_vise_item_enabled(c, "plugin", "foreign.asi", true).is_err());
        symlink(outside, f.root.join("linked"))?;
        fs::write(f.root.join("vise.ini"), "scripts_dir=linked/nested")?;
        assert!(open_target(c, "scripts").is_err());
        assert!(!outside.join("nested").exists());
        assert_eq!(fs::read(&file)?, b"keep");
        Ok(())
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let file = fs::File::create(path)?;
        let mut writer = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, opts)?;
            writer.write_all(data)?;
        }
        writer.finish()?;
        Ok(())
    }

    #[test]
    fn install_asi_dll_and_zip_routes_native_and_vise_and_tracks_overwrites() -> Result<()> {
        let mut f = Fixture::new();
        f.config.paths.mods_dir.clear();
        let staging = f._temp.path().join("incoming");
        fs::create_dir(&staging)?;

        // 1. Direct .asi and .dll install creates default <runner>/mods safely, skips .txt.
        let direct_asi = staging.join("BetterHud.asi");
        let direct_dll = staging.join("ExtraLib.dll");
        let direct_txt = staging.join("notes.txt");
        fs::write(&direct_asi, b"hud-v1")?;
        fs::write(&direct_dll, b"lib-v1")?;
        fs::write(&direct_txt, b"readme")?;

        let report = install_mod_files(&f.config, &[direct_asi.clone(), direct_dll, direct_txt])?;
        let default_mods = f.root.join("mods");
        assert_eq!(report.target_dir, default_mods);
        assert_eq!(report.installed, vec!["BetterHud.asi", "ExtraLib.dll"]);
        assert!(report.overwritten.is_empty());
        assert_eq!(report.skipped, vec!["notes.txt"]);
        assert_eq!(fs::read(default_mods.join("BetterHud.asi"))?, b"hud-v1");
        assert_eq!(fs::read(default_mods.join("ExtraLib.dll"))?, b"lib-v1");

        // 2. Re-installing BetterHud.asi reports overwritten, and installing from target skips itself.
        fs::write(&direct_asi, b"hud-v2")?;
        let overwrite = install_mod_files(
            &f.config,
            &[direct_asi, default_mods.join("ExtraLib.dll")],
        )?;
        assert!(overwrite.installed.is_empty());
        assert_eq!(overwrite.overwritten, vec!["BetterHud.asi"]);
        assert_eq!(overwrite.skipped, vec!["ExtraLib.dll"]);
        assert_eq!(fs::read(default_mods.join("BetterHud.asi"))?, b"hud-v2");

        // 3. ZIP extraction BEFORE VISE is installed: plugins/*.asi falls back to native mods, .luau is skipped.
        let pre_vise_zip = staging.join("pre-vise.zip");
        write_test_zip(
            &pre_vise_zip,
            &[
                ("plugins/Fallback.asi", b"fallback"),
                ("scripts/ignored_without_vise.luau", b"return 1"),
            ],
        )?;
        let pre_vise_report = install_mod_files(&f.config, &[pre_vise_zip])?;
        assert_eq!(pre_vise_report.installed, vec!["Fallback.asi"]);
        assert_eq!(
            pre_vise_report.skipped,
            vec!["scripts/ignored_without_vise.luau"]
        );
        assert_eq!(fs::read(default_mods.join("Fallback.asi"))?, b"fallback");

        // 4. ZIP extraction with VISE installed routes plugins/ and scripts/ cleanly.
        f.install_vise();
        let zip_path = staging.join("bundle.zip");
        write_test_zip(
            &zip_path,
            &[
                ("MyPack/NativeCore.dll", b"core"),
                ("MyPack/plugins/ViseTool.asi", b"vplugin"),
                ("MyPack/scripts/hello.luau", b"print('hi')"),
                ("MyPack/README.md", b"docs"),
                ("__MACOSX/MyPack/._NativeCore.dll", b"mac"),
            ],
        )?;
        let zip_report = install_mod_files(&f.config, &[zip_path])?;
        assert_eq!(
            zip_report.installed,
            vec!["NativeCore.dll", "ViseTool.asi", "hello.luau"]
        );
        assert!(zip_report.overwritten.is_empty());
        assert_eq!(zip_report.skipped.len(), 2);
        assert_eq!(fs::read(default_mods.join("NativeCore.dll"))?, b"core");
        assert_eq!(
            fs::read(f.root.join("plugins").join("ViseTool.asi"))?,
            b"vplugin"
        );
        assert_eq!(
            fs::read(f.root.join("scripts").join("hello.luau"))?,
            b"print('hi')"
        );

        let json = serde_json::to_value(&zip_report)?;
        assert!(json["targetDir"].is_string());
        assert!(json["installed"].is_array());
        assert!(json["overwritten"].is_array());
        assert!(json["skipped"].is_array());
        Ok(())
    }

    #[test]
    fn install_rejects_dangerous_executables_runtime_files_traversal_and_symlinks() -> Result<()> {
        let f = Fixture::new();
        let staging = f._temp.path().join("bad");
        fs::create_dir(&staging)?;

        // Direct dangerous files & runtime files must all fail with zero files installed.
        for bad_name in [
            "installer.exe",
            "run.bat",
            "script.cmd",
            "setup.ps1",
            "dropper.vbs",
            "pack.msi",
            "SDL3.dll",
            "xinput1_4.dll",
        ] {
            let p = staging.join(bad_name);
            fs::write(&p, b"nope")?;
            assert!(
                install_mod_files(&f.config, &[p]).is_err(),
                "accepted dangerous file {bad_name}"
            );
        }

        // ZIP containing a valid .asi AND a dangerous .exe must fail atomically (0 files written).
        let mixed_exe_zip = staging.join("mixed-exe.zip");
        write_test_zip(
            &mixed_exe_zip,
            &[("good.asi", b"ok"), ("payload.exe", b"bad")],
        )?;
        assert!(install_mod_files(&f.config, &[mixed_exe_zip]).is_err());
        assert!(!f.config.paths.mods_dir.join("good.asi").exists());

        // ZIP path traversal (../, ..\, nested traversal, absolute path, drive path) must fail.
        for (idx, bad_entry) in [
            "../escape.asi",
            "..\\escape.asi",
            "nested/../../escape.asi",
            "/abs/escape.asi",
            "\\abs\\escape.asi",
            "C:/escape.asi",
            "C:\\escape.asi",
        ]
        .iter()
        .enumerate()
        {
            let zip_path = staging.join(format!("traversal-{idx}.zip"));
            write_test_zip(&zip_path, &[("ok.asi", b"ok"), (bad_entry, b"evil")])?;
            assert!(
                install_mod_files(&f.config, &[zip_path]).is_err(),
                "accepted traversal entry {bad_entry}"
            );
            assert!(!f.config.paths.mods_dir.join("ok.asi").exists());
        }

        // ZIP symlink entry created via ZipWriter::add_symlink must be rejected atomically.
        let symlink_zip = staging.join("symlink.zip");
        {
            use std::io::Write;
            use zip::write::SimpleFileOptions;
            let file = fs::File::create(&symlink_zip)?;
            let mut writer = zip::ZipWriter::new(file);
            writer.start_file("safe.asi", SimpleFileOptions::default())?;
            writer.write_all(b"ok")?;
            writer.add_symlink("link.asi", "/etc/passwd", SimpleFileOptions::default())?;
            writer.finish()?;
        }
        assert!(install_mod_files(&f.config, &[symlink_zip]).is_err());
        assert!(!f.config.paths.mods_dir.join("safe.asi").exists());
        Ok(())
    }

    #[test]
    fn conflict_detection_reports_same_folder_cross_folder_and_native_vise_collisions() -> Result<()>
    {
        let f = Fixture::new();
        f.install_vise();
        let c = &f.config;
        let extra = open_target(c, "extra")?;
        let default = open_target(c, "default")?;
        let plugins = open_target(c, "plugins")?;
        let scripts = open_target(c, "scripts")?;

        // 1. Cross-folder active native conflict (shadowed)
        fs::write(extra.join("Shared.asi"), b"a")?;
        fs::write(default.join("shared.ASI"), b"b")?;
        // 2. Same-folder native conflict (.dll + .dll.disabled)
        fs::write(default.join("LocalDup.dll"), b"1")?;
        fs::write(default.join("LocalDup.dll.disabled"), b"2")?;
        // 3. Cross-folder non-conflict (one disabled, one enabled)
        fs::write(extra.join("Clean.dll.disabled"), b"off")?;
        fs::write(default.join("Clean.dll"), b"on")?;
        // 4. Native + VISE plugin collision
        fs::write(default.join("BothLoaders.asi"), b"nat")?;
        fs::write(plugins.join("bothloaders.asi"), b"vise")?;
        // 5. VISE script same-folder collision
        fs::create_dir_all(scripts.join(".disabled"))?;
        fs::write(scripts.join("hud.luau"), b"1")?;
        fs::write(scripts.join(".disabled").join("hud.luau"), b"2")?;

        let state = list(c);
        assert_eq!(state.conflicts.len(), 4, "{:?}", state.conflicts);
        let by_name = |name: &str| {
            state
                .conflicts
                .iter()
                .find(|c| c.file_name.eq_ignore_ascii_case(name))
                .cloned()
        };

        let shared = by_name("Shared.asi").expect("cross-folder conflict");
        assert_eq!(shared.kind, "native");
        assert_eq!(shared.locations.len(), 2);

        let local = by_name("LocalDup.dll").expect("same-folder native conflict");
        assert_eq!(local.kind, "native");
        assert_eq!(local.locations.len(), 2);

        let both = by_name("BothLoaders.asi").expect("native+vise conflict");
        assert_eq!(both.kind, "native+vise");
        assert_eq!(both.locations.len(), 2);

        let hud = by_name("hud.luau").expect("vise script conflict");
        assert_eq!(hud.kind, "vise-script");
        assert_eq!(hud.locations.len(), 2);

        assert!(by_name("Clean.dll").is_none());

        let json = serde_json::to_value(&state)?;
        assert_eq!(json["conflicts"].as_array().unwrap().len(), 4);
        assert!(json["conflicts"][0]["fileName"].is_string());
        assert!(json["conflicts"][0]["locations"].is_array());
        Ok(())
    }

    #[test]
    fn mod_profiles_save_apply_builtins_and_custom_and_delete() -> Result<()> {
        let mut f = Fixture::new();
        f.install_vise();
        let base = f._temp.path().join("base");
        fs::create_dir(&base)?;

        let default = open_target(&f.config, "default")?;
        let plugins = open_target(&f.config, "plugins")?;
        let scripts = open_target(&f.config, "scripts")?;

        fs::write(default.join("ModA.asi"), b"a")?;
        fs::write(default.join("ModB.dll.disabled"), b"b")?;
        fs::write(plugins.join("vise-luau.asi"), b"luau")?;
        fs::write(plugins.join("vise-extra.asi.off"), b"extra")?;
        fs::write(scripts.join("camera.luau"), b"cam")?;
        fs::write(scripts.join("debug.luau.disabled"), b"dbg")?;

        // Built-in virtual presets are always listed and cannot be deleted.
        let initial = list_mod_profiles(&base);
        assert_eq!(initial.len(), 2);
        assert_eq!(initial[0].id, VANILLA_PROFILE_ID);
        assert!(initial[0].builtin);
        assert_eq!(initial[1].id, COOP_SAFE_PROFILE_ID);
        assert!(initial[1].builtin);
        assert!(delete_mod_profile(&base, VANILLA_PROFILE_ID).is_err());
        assert!(delete_mod_profile(&base, COOP_SAFE_PROFILE_ID).is_err());

        // Save current custom loadout ("Full Modded").
        f.config.launch.disable_native_mods = false;
        let after_save = save_mod_profile(&base, &f.config, "Full Modded")?;
        assert_eq!(after_save.len(), 3);
        let custom = after_save[2].clone();
        assert!(!custom.builtin);
        assert_eq!(custom.name, "Full Modded");
        assert!(!custom.disable_native_mods);
        assert!(custom.vise_enabled);
        assert_eq!(custom.disabled_mods, vec!["ModB.dll"]);
        assert_eq!(custom.disabled_vise_plugins, vec!["vise-extra.asi"]);
        assert_eq!(custom.disabled_vise_scripts, vec!["debug.luau"]);
        assert!(base.join("mod-profiles.json").is_file());

        // Reject duplicate and empty names.
        assert!(save_mod_profile(&base, &f.config, "  ").is_err());
        assert!(save_mod_profile(&base, &f.config, "full modded").is_err());
        assert!(save_mod_profile(&base, &f.config, "Co-op Safe").is_err());

        // Apply built-in Vanilla -> disables native mods and VISE.
        let vanilla_res = apply_mod_profile(&base, &mut f.config, VANILLA_PROFILE_ID)?;
        assert_eq!(vanilla_res.profile_name, "Vanilla — All Mods Off");
        assert!(vanilla_res.disable_native_mods);
        assert!(f.config.launch.disable_native_mods);
        assert_eq!(vanilla_res.changed_count, 2);
        assert!(!list(&f.config).vise.unwrap().enabled);

        // Apply built-in Co-op Safe when already off -> idempotent (0 changes).
        let coop_res = apply_mod_profile(&base, &mut f.config, COOP_SAFE_PROFILE_ID)?;
        assert_eq!(coop_res.profile_name, "Co-op Safe");
        assert!(coop_res.disable_native_mods);
        assert_eq!(coop_res.changed_count, 0);

        // Flip individual mods/plugins/scripts while offline, then re-apply custom profile!
        set_enabled(&f.config, &default.join("ModA.asi"), false)?;
        set_enabled(&f.config, &default.join("ModB.dll.disabled"), true)?;
        set_vise_item_enabled(&f.config, "plugin", "vise-luau.asi", false)?;
        set_vise_item_enabled(&f.config, "script", "camera.luau", false)?;

        let custom_res = apply_mod_profile(&base, &mut f.config, &custom.id)?;
        assert_eq!(custom_res.profile_name, "Full Modded");
        assert!(!custom_res.disable_native_mods);
        assert!(!f.config.launch.disable_native_mods);
        // disable_native_mods + VISE + ModA + ModB + vise-luau + camera = 6 changes!
        assert_eq!(custom_res.changed_count, 6);

        let restored = list(&f.config);
        assert!(restored.mods.iter().find(|m| m.name == "ModA.asi").unwrap().enabled);
        assert!(!restored.mods.iter().find(|m| m.name == "ModB.dll").unwrap().enabled);
        let vise = restored.vise.unwrap();
        assert!(vise.enabled);
        assert!(vise.plugins.iter().find(|p| p.name == "vise-luau.asi").unwrap().enabled);
        assert!(!vise.plugins.iter().find(|p| p.name == "vise-extra.asi").unwrap().enabled);
        assert!(vise.scripts.iter().find(|s| s.name == "camera.luau").unwrap().enabled);
        assert!(!vise.scripts.iter().find(|s| s.name == "debug.luau").unwrap().enabled);

        let json = serde_json::to_value(&custom_res)?;
        assert_eq!(json["profileName"], "Full Modded");
        assert_eq!(json["disableNativeMods"], false);
        assert_eq!(json["changedCount"], 6);

        // Delete custom profile cleanly.
        let after_delete = delete_mod_profile(&base, &custom.id)?;
        assert_eq!(after_delete.len(), 2);
        assert!(delete_mod_profile(&base, &custom.id).is_err());
        Ok(())
    }
}
