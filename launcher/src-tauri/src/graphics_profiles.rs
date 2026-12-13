use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    config::{self, Config, LaunchOptions},
    save_import::TITLE,
    settings::{self, DEFAULT, SETTINGS, Values, atomic_write},
};

const MAX_PROFILE_NAME_CHARS: usize = 64;

pub const MANAGED_GRAPHICS_KEYS: &[&str] = &[
    "upscaler",
    "upscaler_mode",
    "ray_reconstruction",
    "frame_generation",
    "frame_generator",
    "reflex",
    "texture_detail",
    "display_sync",
    "frame_rate",
    "draw_scale",
    "crowd_density",
    "traffic_density",
    "upscaler_sharpening",
    "upscaler_sharpener",
    "motion_blur",
    "depth_of_field",
    "vignette",
    "aim_vignette",
    "dark_edges",
    "heat_haze",
    "lens_flares",
    "taa",
    "scaling_mode",
];

mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
    where
        T: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Ok(Some(Option::<T>::deserialize(deserializer)?))
    }

    pub fn serialize<T, S>(value: &Option<Option<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Serialize,
        S: Serializer,
    {
        match value {
            Some(Some(inner)) => inner.serialize(serializer),
            Some(None) | None => serializer.serialize_none(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileLaunchOverrides {
    pub console: Option<String>,
    pub resolution: Option<String>,
    pub ultrawide: Option<bool>,
    pub anisotropy: Option<String>,
    pub dlss_preset: Option<String>,
    pub dlss_int8: Option<String>,
    pub auto_mip_bias: Option<bool>,
    #[serde(default, with = "double_option", skip_serializing_if = "Option::is_none")]
    pub mip_bias: Option<Option<f32>>,
    pub use_mfg_unlocker: Option<bool>,
    pub frame_generation_ui: Option<bool>,
    pub async_compute: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicsProfile {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub created_at: Option<u64>,
    pub launch: ProfileLaunchOverrides,
    pub settings: Values,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedGraphicsProfile {
    pub profile_id: String,
    pub profile_name: String,
    pub launch: LaunchOptions,
    pub settings: Values,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct StoredProfiles {
    profiles: Vec<GraphicsProfile>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn resolve_path(data_dir: &Path, fallback_base: &Path) -> PathBuf {
    let root = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        data_dir.to_path_buf()
    };
    root.join(TITLE).join("graphics-profiles.json")
}

pub fn builtin_profiles() -> Vec<GraphicsProfile> {
    vec![
        GraphicsProfile {
            id: "8gb-smooth".into(),
            name: "8 GB Smooth".into(),
            builtin: true,
            created_at: None,
            launch: ProfileLaunchOverrides {
                console: Some("series-s".into()),
                anisotropy: Some("16".into()),
                auto_mip_bias: Some(true),
                mip_bias: Some(None),
                ..Default::default()
            },
            settings: BTreeMap::from([
                ("upscaler".into(), "dlss".into()),
                ("upscaler_mode".into(), "balanced".into()),
                ("texture_detail".into(), "1 level down".into()),
                ("ray_reconstruction".into(), "off".into()),
                ("frame_generation".into(), "default".into()),
                ("display_sync".into(), "vrr".into()),
                ("reflex".into(), "on".into()),
                ("draw_scale".into(), "100%".into()),
                ("crowd_density".into(), "100%".into()),
                ("traffic_density".into(), "100%".into()),
            ]),
        },
        GraphicsProfile {
            id: "max-quality".into(),
            name: "Max Visual Quality".into(),
            builtin: true,
            created_at: None,
            launch: ProfileLaunchOverrides {
                console: Some("series-x".into()),
                anisotropy: Some("16".into()),
                auto_mip_bias: Some(false),
                mip_bias: Some(Some(-0.5)),
                ..Default::default()
            },
            settings: BTreeMap::from([
                ("upscaler".into(), "dlss".into()),
                ("upscaler_mode".into(), "quality".into()),
                ("texture_detail".into(), "full".into()),
                ("ray_reconstruction".into(), "on".into()),
                ("frame_generation".into(), "default".into()),
                ("display_sync".into(), "vrr".into()),
                ("reflex".into(), "on".into()),
                ("draw_scale".into(), "100%".into()),
                ("crowd_density".into(), "100%".into()),
                ("traffic_density".into(), "100%".into()),
            ]),
        },
        GraphicsProfile {
            id: "balanced-vrr".into(),
            name: "Balanced VRR + FG".into(),
            builtin: true,
            created_at: None,
            launch: ProfileLaunchOverrides {
                console: Some("series-s".into()),
                anisotropy: Some("8".into()),
                auto_mip_bias: Some(true),
                mip_bias: Some(None),
                ..Default::default()
            },
            settings: BTreeMap::from([
                ("upscaler".into(), "dlss".into()),
                ("upscaler_mode".into(), "quality".into()),
                ("texture_detail".into(), "full".into()),
                ("ray_reconstruction".into(), "off".into()),
                ("frame_generation".into(), "2x".into()),
                ("frame_generator".into(), "dlss".into()),
                ("display_sync".into(), "vrr".into()),
                ("reflex".into(), "on".into()),
            ]),
        },
    ]
}

fn is_builtin_id(id: &str) -> bool {
    builtin_profiles().iter().any(|p| p.id == id)
}

fn load_custom(path: &Path) -> Result<Vec<GraphicsProfile>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("Reading {}", path.display())),
    };
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let stored: StoredProfiles = serde_json::from_slice(json)
        .with_context(|| format!("Parsing {}", path.display()))?;
    Ok(stored
        .profiles
        .into_iter()
        .filter(|p| !p.builtin && !is_builtin_id(&p.id) && !p.id.trim().is_empty())
        .collect())
}

fn save_custom(path: &Path, custom: &[GraphicsProfile]) -> Result<()> {
    let payload = StoredProfiles {
        profiles: custom.to_vec(),
    };
    let mut bytes = serde_json::to_vec_pretty(&payload)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

pub fn list(data_dir: &Path, fallback_base: &Path) -> Result<Vec<GraphicsProfile>> {
    let mut all = builtin_profiles();
    let custom = load_custom(&resolve_path(data_dir, fallback_base))?;
    all.extend(custom);
    Ok(all)
}

pub fn resolve_profile_name(
    data_dir: &Path,
    fallback_base: &Path,
    active_id: Option<&str>,
) -> Option<String> {
    let id = active_id?.trim();
    if id.is_empty() {
        return None;
    }
    list(data_dir, fallback_base)
        .ok()?
        .into_iter()
        .find(|p| p.id == id)
        .map(|p| p.name)
}

fn validate_profile_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    ensure!(!name.is_empty(), "Enter a graphics profile name.");
    ensure!(
        name.chars().count() <= MAX_PROFILE_NAME_CHARS,
        "Graphics profile name must be at most {MAX_PROFILE_NAME_CHARS} characters."
    );
    ensure!(
        !name.chars().any(char::is_control),
        "Graphics profile name contains invalid control characters."
    );
    Ok(name.to_owned())
}

fn make_unique_id(name: &str, existing: &[GraphicsProfile]) -> String {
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
    while existing.iter().any(|p| p.id == candidate) || is_builtin_id(&candidate) {
        candidate = format!("{base}-{suffix}");
        suffix += 1;
    }
    candidate
}

fn sanitize_profile_settings(settings: Values) -> Values {
    settings
        .into_iter()
        .filter(|(k, v)| {
            v != DEFAULT
                && SETTINGS
                    .iter()
                    .any(|def| !def.at_launch() && !def.ini_only() && def.key == k)
        })
        .collect()
}

pub fn save(
    fallback_base: &Path,
    config: &Config,
    name: String,
    settings: Values,
    include_display: bool,
) -> Result<Vec<GraphicsProfile>> {
    let name = validate_profile_name(&name)?;
    if !config.paths.data_dir.as_os_str().is_empty() {
        config::data_dir(&config.paths.data_dir)?;
    }
    let path = resolve_path(&config.paths.data_dir, fallback_base);
    let mut custom = load_custom(&path)?;
    let builtins = builtin_profiles();
    ensure!(
        !builtins
            .iter()
            .chain(custom.iter())
            .any(|p| p.name.eq_ignore_ascii_case(&name)),
        "A graphics profile named '{name}' already exists."
    );
    let mut all_existing = builtins;
    all_existing.extend(custom.iter().cloned());
    let id = make_unique_id(&name, &all_existing);

    let launch = ProfileLaunchOverrides {
        console: Some(config.launch.console.clone()),
        resolution: include_display.then(|| config.launch.resolution.clone()),
        ultrawide: include_display.then_some(config.launch.ultrawide),
        anisotropy: Some(config.launch.anisotropy.clone()),
        dlss_preset: Some(config.launch.dlss_preset.clone()),
        dlss_int8: Some(config.launch.dlss_int8.clone()),
        auto_mip_bias: Some(config.launch.auto_mip_bias),
        mip_bias: Some(config.launch.mip_bias),
        use_mfg_unlocker: Some(config.launch.use_mfg_unlocker),
        frame_generation_ui: Some(config.launch.frame_generation_ui),
        async_compute: Some(config.launch.async_compute),
    };

    custom.push(GraphicsProfile {
        id,
        name,
        builtin: false,
        created_at: Some(now_secs()),
        launch,
        settings: sanitize_profile_settings(settings),
    });
    save_custom(&path, &custom)?;
    list(&config.paths.data_dir, fallback_base)
}

pub fn apply(
    fallback_base: &Path,
    config: &Config,
    id: &str,
) -> Result<AppliedGraphicsProfile> {
    let profiles = list(&config.paths.data_dir, fallback_base)?;
    let profile = profiles
        .into_iter()
        .find(|p| p.id == id)
        .with_context(|| format!("Graphics profile '{id}' was not found"))?;

    let mut new_config = config.clone();
    let ov = &profile.launch;
    if let Some(ref console) = ov.console {
        new_config.launch.console = console.clone();
    }
    if let Some(ref resolution) = ov.resolution {
        new_config.launch.resolution = resolution.clone();
    }
    if let Some(ultrawide) = ov.ultrawide {
        new_config.launch.ultrawide = ultrawide;
    }
    if let Some(ref anisotropy) = ov.anisotropy {
        new_config.launch.anisotropy = anisotropy.clone();
    }
    if let Some(ref dlss_preset) = ov.dlss_preset {
        new_config.launch.dlss_preset = dlss_preset.clone();
    }
    if let Some(ref dlss_int8) = ov.dlss_int8 {
        new_config.launch.dlss_int8 = dlss_int8.clone();
    }
    if let Some(auto_mip_bias) = ov.auto_mip_bias {
        new_config.launch.auto_mip_bias = auto_mip_bias;
    }
    if let Some(mip_bias) = ov.mip_bias {
        if let Some(v) = mip_bias {
            ensure!(v.is_finite(), "Mip bias must be a finite number");
        }
        new_config.launch.mip_bias = mip_bias;
    }
    if let Some(use_mfg_unlocker) = ov.use_mfg_unlocker {
        new_config.launch.use_mfg_unlocker = use_mfg_unlocker;
    }
    if let Some(frame_generation_ui) = ov.frame_generation_ui {
        new_config.launch.frame_generation_ui = frame_generation_ui;
    }
    if let Some(async_compute) = ov.async_compute {
        new_config.launch.async_compute = async_compute;
    }
    new_config.launch.active_graphics_profile = Some(profile.id.clone());

    // Validate full Config before touching settings.ini or launcher-config.json.
    new_config.validate()?;
    let dir = config::data_dir(&config.paths.data_dir)?;

    let mut changes = Values::new();
    for &key in MANAGED_GRAPHICS_KEYS {
        changes.insert(key.to_owned(), DEFAULT.to_owned());
    }
    for (key, value) in &profile.settings {
        changes.insert(key.clone(), value.clone());
    }

    let applied_settings = settings::save(&dir, &changes)?;
    new_config.save(fallback_base)?;

    Ok(AppliedGraphicsProfile {
        profile_id: profile.id,
        profile_name: profile.name,
        launch: new_config.launch,
        settings: applied_settings,
    })
}

pub fn delete(fallback_base: &Path, config: &Config, id: &str) -> Result<Vec<GraphicsProfile>> {
    ensure!(!is_builtin_id(id), "Built-in graphics profiles cannot be deleted.");
    if !config.paths.data_dir.as_os_str().is_empty() {
        config::data_dir(&config.paths.data_dir)?;
    }
    let path = resolve_path(&config.paths.data_dir, fallback_base);
    let mut custom = load_custom(&path)?;
    let before = custom.len();
    custom.retain(|p| p.id != id);
    ensure!(custom.len() < before, "Graphics profile '{id}' was not found.");
    save_custom(&path, &custom)?;
    list(&config.paths.data_dir, fallback_base)
}

pub fn rename(
    fallback_base: &Path,
    config: &Config,
    id: &str,
    new_name: String,
) -> Result<Vec<GraphicsProfile>> {
    ensure!(!is_builtin_id(id), "Built-in graphics profiles cannot be renamed.");
    let new_name = validate_profile_name(&new_name)?;
    if !config.paths.data_dir.as_os_str().is_empty() {
        config::data_dir(&config.paths.data_dir)?;
    }
    let path = resolve_path(&config.paths.data_dir, fallback_base);
    let mut custom = load_custom(&path)?;
    let builtins = builtin_profiles();
    ensure!(
        !builtins
            .iter()
            .chain(custom.iter())
            .any(|p| p.id != id && p.name.eq_ignore_ascii_case(&new_name)),
        "A graphics profile named '{new_name}' already exists."
    );
    let target = custom
        .iter_mut()
        .find(|p| p.id == id)
        .with_context(|| format!("Graphics profile '{id}' was not found."))?;
    target.name = new_name;
    save_custom(&path, &custom)?;
    list(&config.paths.data_dir, fallback_base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_option_distinguishes_missing_null_and_float() {
        let missing: ProfileLaunchOverrides = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.mip_bias, None);
        let serialized_missing = serde_json::to_value(&missing).unwrap();
        assert!(serialized_missing.get("mipBias").is_none());

        let cleared: ProfileLaunchOverrides =
            serde_json::from_str(r#"{"mipBias":null}"#).unwrap();
        assert_eq!(cleared.mip_bias, Some(None));
        let serialized_cleared = serde_json::to_value(&cleared).unwrap();
        assert_eq!(serialized_cleared["mipBias"], serde_json::Value::Null);

        let valued: ProfileLaunchOverrides =
            serde_json::from_str(r#"{"mipBias":-0.5}"#).unwrap();
        assert_eq!(valued.mip_bias, Some(Some(-0.5)));
        let serialized_valued = serde_json::to_value(&valued).unwrap();
        assert_eq!(serialized_valued["mipBias"], serde_json::json!(-0.5));
    }

    #[test]
    fn builtin_presets_apply_and_reset_unmanaged_keys_without_overwriting_display() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("launcher");
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let mut config = Config::default();
        config.paths.data_dir = data_dir.clone();
        config.launch.resolution = "3440x1440".into();
        config.launch.ultrawide = true;
        config.save(&base).unwrap();

        let presets = list(&data_dir, &base).unwrap();
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[0].id, "8gb-smooth");
        assert_eq!(presets[1].id, "max-quality");
        assert_eq!(presets[2].id, "balanced-vrr");

        // Apply Max Visual Quality -> sets mip_bias = Some(-0.5), ray_reconstruction = on.
        let max_applied = apply(&base, &config, "max-quality").unwrap();
        assert_eq!(max_applied.profile_id, "max-quality");
        assert_eq!(max_applied.launch.console, "series-x");
        assert_eq!(max_applied.launch.mip_bias, Some(-0.5));
        assert!(!max_applied.launch.auto_mip_bias);
        assert_eq!(max_applied.launch.resolution, "3440x1440");
        assert!(max_applied.launch.ultrawide);
        assert_eq!(max_applied.settings.get("ray_reconstruction").map(String::as_str), Some("on"));

        // Also write a managed key not present in 8gb-smooth (e.g. frame_generator = fsr).
        settings::save(
            &data_dir,
            &Values::from([("frame_generator".into(), "fsr".into())]),
        )
        .unwrap();

        // Now apply Balanced VRR + FG, then switch to 8 GB Smooth and verify stale overrides reset.
        config.launch = max_applied.launch;
        let bal_applied = apply(&base, &config, "balanced-vrr").unwrap();
        assert_eq!(bal_applied.settings.get("frame_generation").map(String::as_str), Some("2x"));
        assert_eq!(bal_applied.settings.get("frame_generator").map(String::as_str), Some("dlss"));
        assert_eq!(bal_applied.launch.mip_bias, None);

        config.launch = bal_applied.launch;
        let smooth_applied = apply(&base, &config, "8gb-smooth").unwrap();
        assert_eq!(smooth_applied.launch.console, "series-s");
        assert_eq!(smooth_applied.launch.anisotropy, "16");
        assert!(smooth_applied.launch.auto_mip_bias);
        assert_eq!(smooth_applied.launch.mip_bias, None);
        assert_eq!(smooth_applied.launch.active_graphics_profile.as_deref(), Some("8gb-smooth"));
        assert_eq!(smooth_applied.settings.get("upscaler_mode").map(String::as_str), Some("balanced"));
        assert_eq!(smooth_applied.settings.get("texture_detail").map(String::as_str), Some("1 level down"));
        assert!(!smooth_applied.settings.contains_key("frame_generation"));
        assert!(!smooth_applied.settings.contains_key("frame_generator"));

        // launcher-config.json was saved in `base`, not `data_dir`.
        assert!(base.join("launcher-config.json").is_file());
        assert!(!data_dir.join("launcher-config.json").exists());
        let reloaded = Config::load(&base).unwrap();
        assert_eq!(reloaded.launch.active_graphics_profile.as_deref(), Some("8gb-smooth"));
    }

    #[test]
    fn custom_profile_save_rename_delete_and_builtin_protection() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("launcher");
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let mut config = Config::default();
        config.paths.data_dir = data_dir.clone();
        config.launch.console = "series-x".into();
        config.launch.resolution = "2560x1440".into();
        config.launch.ultrawide = false;
        config.launch.mip_bias = Some(-0.25);

        let custom_settings = Values::from([
            ("upscaler".into(), "fsr".into()),
            ("upscaler_mode".into(), "77%".into()),
            ("motion_blur".into(), "off".into()),
        ]);

        let list_after_save = save(&base, &config, "My Custom Preset".into(), custom_settings, true).unwrap();
        assert_eq!(list_after_save.len(), 4);
        let custom = list_after_save.last().unwrap().clone();
        assert!(!custom.builtin);
        assert_eq!(custom.name, "My Custom Preset");
        assert_eq!(custom.launch.resolution.as_deref(), Some("2560x1440"));
        assert_eq!(custom.launch.mip_bias, Some(Some(-0.25)));

        // Duplicate name rejected (including built-in names case-insensitively).
        assert!(save(&base, &config, "8 gb smooth".into(), Values::new(), false).is_err());
        assert!(save(&base, &config, "my custom preset".into(), Values::new(), false).is_err());

        // Built-in delete/rename rejected.
        assert!(delete(&base, &config, "8gb-smooth").is_err());
        assert!(rename(&base, &config, "max-quality", "Other".into()).is_err());

        // Rename custom works.
        let list_after_rename = rename(&base, &config, &custom.id, "Renamed Preset".into()).unwrap();
        assert_eq!(list_after_rename.last().unwrap().name, "Renamed Preset");

        // Delete custom works.
        let list_after_delete = delete(&base, &config, &custom.id).unwrap();
        assert_eq!(list_after_delete.len(), 3);
    }
}
