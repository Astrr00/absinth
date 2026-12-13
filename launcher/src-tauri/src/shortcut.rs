//! Desktop Quick-Play Shortcut (#77): creates `Absinth (Quick Play).lnk`
//! pointing to `absinth-launcher.exe --play`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

pub const SHORTCUT_FILENAME: &str = "Absinth (Quick Play).lnk";
pub const QUICK_PLAY_ARG: &str = "--play";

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

/// Creates `Absinth (Quick Play).lnk` inside `dest_dir` targeting `target_exe`
/// with `--play`. Uses environment variables for every path passed to
/// `WScript.Shell` so quotes, `$`, backticks, or spaces can never inject syntax.
#[cfg(windows)]
pub fn create_shortcut_in(dest_dir: &Path, target_exe: &Path) -> Result<ShortcutResult> {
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

    let shortcut_path = dest_dir.join(SHORTCUT_FILENAME);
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
        .env("ABSINTH_LNK_ARGS", QUICK_PLAY_ARG)
        .env("ABSINTH_LNK_WORKDIR", &workdir_str)
        .env("ABSINTH_LNK_ICON", &icon_str)
        .env(
            "ABSINTH_LNK_DESC",
            "Launch Grand Theft Auto VI directly with Absinth",
        )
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
pub fn create_shortcut_in(_dest_dir: &Path, _target_exe: &Path) -> Result<ShortcutResult> {
    bail!("Desktop shortcuts are only supported on Windows.")
}

/// Creates `Absinth (Quick Play).lnk` on the current user's Windows Desktop
/// pointing to the running launcher executable with `--play`.
pub fn create_desktop_shortcut() -> Result<ShortcutResult> {
    let desktop = desktop_dir()?;
    let exe = std::env::current_exe().context("Locating absinth-launcher.exe")?;
    create_shortcut_in(&desktop, &exe)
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
}
