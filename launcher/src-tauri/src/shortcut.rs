//! Desktop Quick-Play Shortcuts (#77, Paket 4): creates `.lnk` shortcuts
//! pointing to `absinth-launcher.exe` with `--play`, `--play-coop`, or `--play-photo`.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

#[cfg(test)]
pub const SHORTCUT_FILENAME: &str = "Absinth (Quick Play).lnk";
pub const STANDARD_SHORTCUT_FILENAME: &str = "Absinth.lnk";
pub const COOP_SHORTCUT_FILENAME: &str = "Absinth (Co-op).lnk";
pub const PHOTO_SHORTCUT_FILENAME: &str = "Absinth (Photo Studio).lnk";

pub const QUICK_PLAY_ARG: &str = "--play";
pub const QUICK_PLAY_COOP_ARG: &str = "--play-coop";
pub const QUICK_PLAY_PHOTO_ARG: &str = "--play-photo";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchPreset {
    Standard,
    Coop,
    Photo,
}

impl LaunchPreset {
    pub fn parse(mode: &str) -> Result<Self> {
        match mode.trim().to_ascii_lowercase().as_str() {
            "standard" => Ok(Self::Standard),
            "coop" | "co-op" => Ok(Self::Coop),
            "photo" | "photo-studio" => Ok(Self::Photo),
            other => bail!("Unknown quick-launch mode: {other}"),
        }
    }

    pub fn from_cli_arg(arg: &OsStr) -> Option<Self> {
        if arg.eq_ignore_ascii_case(QUICK_PLAY_ARG) {
            Some(Self::Standard)
        } else if arg.eq_ignore_ascii_case(QUICK_PLAY_COOP_ARG) {
            Some(Self::Coop)
        } else if arg.eq_ignore_ascii_case(QUICK_PLAY_PHOTO_ARG) {
            Some(Self::Photo)
        } else {
            None
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Coop => "coop",
            Self::Photo => "photo",
        }
    }

    pub const fn cli_arg(self) -> &'static str {
        match self {
            Self::Standard => QUICK_PLAY_ARG,
            Self::Coop => QUICK_PLAY_COOP_ARG,
            Self::Photo => QUICK_PLAY_PHOTO_ARG,
        }
    }

    pub const fn shortcut_filename(self) -> &'static str {
        match self {
            Self::Standard => STANDARD_SHORTCUT_FILENAME,
            Self::Coop => COOP_SHORTCUT_FILENAME,
            Self::Photo => PHOTO_SHORTCUT_FILENAME,
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Standard => "Launch Grand Theft Auto VI directly with Absinth",
            Self::Coop => "Launch Grand Theft Auto VI in Co-op mode with Absinth",
            Self::Photo => "Launch Grand Theft Auto VI in Photo Studio mode with Absinth",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutResult {
    pub path: PathBuf,
}

#[cfg(windows)]
pub fn desktop_dir() -> Result<PathBuf> {
    use std::ffi::c_void;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // FOLDERID_Desktop = {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}
    const FOLDERID_DESKTOP: Guid = Guid {
        data1: 0xB4BF_CC3A,
        data2: 0xDB2C,
        data3: 0x424C,
        data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
    };

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: *mut c_void,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: `FOLDERID_DESKTOP` is a valid GUID; Windows allocates `raw` with CoTaskMemAlloc.
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_DESKTOP, 0, std::ptr::null_mut(), &mut raw) };
    if hr == 0 && !raw.is_null() {
        let mut len = 0usize;
        // SAFETY: `raw` is a NUL-terminated UTF-16 string returned by SHGetKnownFolderPath.
        let text = unsafe {
            while *raw.add(len) != 0 && len < 32768 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
            CoTaskMemFree(raw.cast());
            s
        };
        let path = PathBuf::from(text);
        if path.is_dir() {
            return Ok(path);
        }
    }

    let fallback = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("Desktop"))
        .context("Could not locate the Windows Desktop folder")?;
    ensure!(
        fallback.is_dir(),
        "Desktop folder does not exist: {}",
        fallback.display()
    );
    Ok(fallback)
}

#[cfg(not(windows))]
pub fn desktop_dir() -> Result<PathBuf> {
    bail!("Desktop shortcuts are only supported on Windows.")
}

fn validate_no_nul(path: &Path, label: &str) -> Result<String> {
    let text = path.to_string_lossy();
    ensure!(
        !text.contains('\0'),
        "{label} contains an invalid NUL character"
    );
    Ok(text.into_owned())
}

#[cfg(windows)]
fn write_shortcut_in(
    dest_dir: &Path,
    target_exe: &Path,
    filename: &str,
    cli_arg: &str,
    description: &str,
) -> Result<ShortcutResult> {
    ensure!(
        dest_dir.is_absolute() && dest_dir.is_dir(),
        "Destination folder does not exist: {}",
        dest_dir.display()
    );
    ensure!(
        target_exe.is_absolute() && target_exe.is_file(),
        "Launcher executable does not exist: {}",
        target_exe.display()
    );

    let shortcut_path = dest_dir.join(filename);
    let work_dir = target_exe
        .parent()
        .context("Launcher executable has no parent directory")?;

    let lnk_str = validate_no_nul(&shortcut_path, "Shortcut path")?;
    let target_str = validate_no_nul(target_exe, "Target executable")?;
    let workdir_str = validate_no_nul(work_dir, "Working directory")?;
    let icon_str = format!("{target_str},0");

    // All values come strictly from environment variables — zero string interpolation.
    const SCRIPT: &str = concat!(
        "$ErrorActionPreference = 'Stop'; ",
        "$shell = New-Object -ComObject WScript.Shell; ",
        "$lnk = $shell.CreateShortcut($env:ABSINTH_LNK_PATH); ",
        "$lnk.TargetPath = $env:ABSINTH_LNK_TARGET; ",
        "$lnk.Arguments = $env:ABSINTH_LNK_ARGS; ",
        "$lnk.WorkingDirectory = $env:ABSINTH_LNK_WORKDIR; ",
        "$lnk.IconLocation = $env:ABSINTH_LNK_ICON; ",
        "$lnk.Description = $env:ABSINTH_LNK_DESC; ",
        "$lnk.Save()"
    );

    let output = crate::process::command("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            SCRIPT,
        ])
        .env("ABSINTH_LNK_PATH", &lnk_str)
        .env("ABSINTH_LNK_TARGET", &target_str)
        .env("ABSINTH_LNK_ARGS", cli_arg)
        .env("ABSINTH_LNK_WORKDIR", &workdir_str)
        .env("ABSINTH_LNK_ICON", &icon_str)
        .env("ABSINTH_LNK_DESC", description)
        .output()
        .context("Running PowerShell to create Desktop shortcut")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if stderr.is_empty() {
            bail!("Failed to create Desktop shortcut.");
        }
        bail!("Failed to create Desktop shortcut: {stderr}");
    }

    let meta = fs::metadata(&shortcut_path)
        .with_context(|| format!("Verifying created shortcut {}", shortcut_path.display()))?;
    ensure!(meta.is_file() && meta.len() >= 76, "Shortcut file was not written cleanly.");

    Ok(ShortcutResult {
        path: shortcut_path,
    })
}

#[cfg(not(windows))]
fn write_shortcut_in(
    _dest_dir: &Path,
    _target_exe: &Path,
    _filename: &str,
    _cli_arg: &str,
    _description: &str,
) -> Result<ShortcutResult> {
    bail!("Desktop shortcuts are only supported on Windows.")
}

/// Creates `Absinth (Quick Play).lnk` inside `dest_dir` targeting `target_exe`
/// with `--play`. Uses environment variables for every path passed to
/// `WScript.Shell` so quotes, `$`, backticks, or spaces can never inject syntax.
#[cfg(test)]
pub fn create_shortcut_in(dest_dir: &Path, target_exe: &Path) -> Result<ShortcutResult> {
    write_shortcut_in(
        dest_dir,
        target_exe,
        SHORTCUT_FILENAME,
        QUICK_PLAY_ARG,
        LaunchPreset::Standard.description(),
    )
}

/// Creates a mode-specific desktop shortcut (`Absinth.lnk`, `Absinth (Co-op).lnk`,
/// or `Absinth (Photo Studio).lnk`) inside `dest_dir` with its matching CLI flag.
pub fn create_shortcut_for_mode_in(
    dest_dir: &Path,
    target_exe: &Path,
    preset: LaunchPreset,
) -> Result<ShortcutResult> {
    write_shortcut_in(
        dest_dir,
        target_exe,
        preset.shortcut_filename(),
        preset.cli_arg(),
        preset.description(),
    )
}

/// Creates a Quick-Launch Desktop shortcut on the current user's Windows Desktop
/// for `"standard"` (default), `"coop"`, or `"photo"`.
pub fn create_desktop_shortcut(mode: Option<&str>) -> Result<ShortcutResult> {
    let desktop = desktop_dir()?;
    let exe = std::env::current_exe().context("Locating absinth-launcher.exe")?;
    let preset = match mode.map(str::trim).filter(|m| !m.is_empty()) {
        Some(raw) => LaunchPreset::parse(raw)?,
        None => LaunchPreset::Standard,
    };
    create_shortcut_for_mode_in(&desktop, &exe, preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn desktop_dir_resolves_to_existing_absolute_directory() {
        let desktop = desktop_dir().unwrap();
        assert!(desktop.is_absolute());
        assert!(desktop.is_dir());
    }

    #[test]
    fn rejects_relative_or_missing_paths_without_creating_anything() {
        let temp = tempfile::tempdir().unwrap();
        let exe = temp.path().join("absinth-launcher.exe");
        fs::write(&exe, b"MZ").unwrap();

        assert!(create_shortcut_in(Path::new("relative"), &exe).is_err());
        assert!(create_shortcut_in(&temp.path().join("missing"), &exe).is_err());
        assert!(create_shortcut_in(temp.path(), &temp.path().join("missing.exe")).is_err());
        assert!(!temp.path().join(SHORTCUT_FILENAME).exists());
    }

    #[cfg(windows)]
    #[test]
    fn creates_valid_windows_lnk_in_temp_dir_with_special_characters_and_play_flag() {
        let temp = tempfile::tempdir().unwrap();
        // Spaces, single quote, and `$` verify zero PowerShell interpolation bugs.
        let dest = temp.path().join("Desktop O'Brien $1");
        let app_dir = temp.path().join("Install O'Brien $2");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        let exe = app_dir.join("absinth-launcher.exe");
        fs::write(&exe, b"MZstub").unwrap();

        let created = create_shortcut_in(&dest, &exe).unwrap();
        assert_eq!(created.path, dest.join(SHORTCUT_FILENAME));
        let bytes = fs::read(&created.path).unwrap();
        // Windows Shell Link (.lnk) binary header starts with HeaderSize = 0x0000004C.
        assert!(bytes.starts_with(&[0x4C, 0x00, 0x00, 0x00]), "missing .lnk magic header");

        // Read the created shortcut back via WScript.Shell to verify target and `--play`.
        const READ_SCRIPT: &str = concat!(
            "$shell = New-Object -ComObject WScript.Shell; ",
            "$lnk = $shell.CreateShortcut($env:ABSINTH_LNK_PATH); ",
            "Write-Output $lnk.TargetPath; ",
            "Write-Output $lnk.Arguments; ",
            "Write-Output $lnk.WorkingDirectory"
        );
        let out = crate::process::command("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                READ_SCRIPT,
            ])
            .env("ABSINTH_LNK_PATH", created.path.as_os_str())
            .output()
            .unwrap();
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        assert_eq!(lines.len(), 3, "unexpected output: {text:?}");
        assert!(lines[0].eq_ignore_ascii_case(&exe.to_string_lossy()), "target: {}", lines[0]);
        assert_eq!(lines[1], QUICK_PLAY_ARG);
        assert!(
            lines[2].eq_ignore_ascii_case(&app_dir.to_string_lossy()),
            "workdir: {}",
            lines[2]
        );
    }

    #[test]
    fn launch_preset_parses_modes_and_cli_args_cleanly() {
        assert_eq!(LaunchPreset::parse("standard").unwrap(), LaunchPreset::Standard);
        assert_eq!(LaunchPreset::parse(" STANDARD ").unwrap(), LaunchPreset::Standard);
        assert_eq!(LaunchPreset::parse("coop").unwrap(), LaunchPreset::Coop);
        assert_eq!(LaunchPreset::parse("Co-Op").unwrap(), LaunchPreset::Coop);
        assert_eq!(LaunchPreset::parse("photo").unwrap(), LaunchPreset::Photo);
        assert_eq!(LaunchPreset::parse("photo-studio").unwrap(), LaunchPreset::Photo);
        assert!(LaunchPreset::parse("invalid").is_err());

        assert_eq!(
            LaunchPreset::from_cli_arg(OsStr::new("--play")),
            Some(LaunchPreset::Standard)
        );
        assert_eq!(
            LaunchPreset::from_cli_arg(OsStr::new("--PLAY-COOP")),
            Some(LaunchPreset::Coop)
        );
        assert_eq!(
            LaunchPreset::from_cli_arg(OsStr::new("--play-photo")),
            Some(LaunchPreset::Photo)
        );
        assert_eq!(LaunchPreset::from_cli_arg(OsStr::new("--other")), None);

        assert_eq!(LaunchPreset::Standard.shortcut_filename(), "Absinth.lnk");
        assert_eq!(LaunchPreset::Standard.cli_arg(), "--play");
        assert_eq!(LaunchPreset::Coop.shortcut_filename(), "Absinth (Co-op).lnk");
        assert_eq!(LaunchPreset::Coop.cli_arg(), "--play-coop");
        assert_eq!(LaunchPreset::Photo.shortcut_filename(), "Absinth (Photo Studio).lnk");
        assert_eq!(LaunchPreset::Photo.cli_arg(), "--play-photo");
    }

    #[cfg(windows)]
    #[test]
    fn creates_mode_shortcuts_with_expected_filenames_args_and_descriptions() {
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("Desktop");
        let app_dir = temp.path().join("Absinth");
        fs::create_dir_all(&dest).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        let exe = app_dir.join("absinth-launcher.exe");
        fs::write(&exe, b"MZstub").unwrap();

        const READ_SCRIPT: &str = concat!(
            "$shell = New-Object -ComObject WScript.Shell; ",
            "$lnk = $shell.CreateShortcut($env:ABSINTH_LNK_PATH); ",
            "Write-Output $lnk.TargetPath; ",
            "Write-Output $lnk.Arguments; ",
            "Write-Output $lnk.Description"
        );

        for (preset, expected_name, expected_arg) in [
            (LaunchPreset::Standard, "Absinth.lnk", "--play"),
            (LaunchPreset::Coop, "Absinth (Co-op).lnk", "--play-coop"),
            (LaunchPreset::Photo, "Absinth (Photo Studio).lnk", "--play-photo"),
        ] {
            let created = create_shortcut_for_mode_in(&dest, &exe, preset).unwrap();
            assert_eq!(created.path, dest.join(expected_name));
            let bytes = fs::read(&created.path).unwrap();
            assert!(bytes.starts_with(&[0x4C, 0x00, 0x00, 0x00]));

            let out = crate::process::command("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    READ_SCRIPT,
                ])
                .env("ABSINTH_LNK_PATH", created.path.as_os_str())
                .output()
                .unwrap();
            assert!(out.status.success());
            let text = String::from_utf8_lossy(&out.stdout);
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            assert_eq!(lines.len(), 3, "unexpected output for {expected_name}: {text:?}");
            assert!(lines[0].eq_ignore_ascii_case(&exe.to_string_lossy()));
            assert_eq!(lines[1], expected_arg);
            assert_eq!(lines[2], preset.description());
        }
    }
}
