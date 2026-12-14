//! One-Click Crash Analyzer & Privacy-Redacted Support Bundle Exporter.
//!
//! Reads the latest launcher & runtime logs (`<base>/logs/launcher.log` and
//! `<data_dir>/7952987A/crashes.log`), classifies common Absinth / D3D12 /
//! memory / driver / archive / mod faults, and exports an anonymized support
//! ZIP bundle with Windows usernames and user-profile paths scrubbed.

use std::{
    env,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{
    config::{self, Config},
    pcsetup,
    save_import::{TITLE, linked},
    session_history, settings, updater,
};

pub const MAX_LOG_TAIL_BYTES: usize = 512 * 1024;
const MAX_CRASH_LOG_TAIL_BYTES: usize = 128 * 1024;
const MAX_EVIDENCE_LINES: usize = 5;
const MAX_EVIDENCE_CHARS: usize = 220;
const MAX_SUMMARY_SESSIONS: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashAnalysis {
    pub severity: String,
    pub code: String,
    pub title: String,
    pub summary: String,
    pub evidence: Vec<String>,
    pub recommendations: Vec<String>,
    pub quick_action: Option<String>,
    pub log_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportBundleResult {
    pub destination: PathBuf,
    pub size_bytes: u64,
    pub included_files: Vec<String>,
    pub diagnosis_code: String,
}

fn effective_data_dir(base: &Path, config: &Config) -> PathBuf {
    if config.paths.data_dir.as_os_str().is_empty() {
        base.join("data")
    } else {
        config.paths.data_dir.clone()
    }
}

fn launcher_log_path(base: &Path) -> PathBuf {
    base.join("logs").join("launcher.log")
}

fn crashes_log_candidates(base: &Path, config: &Config) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let data = effective_data_dir(base, config);
    paths.push(data.join(TITLE).join("crashes.log"));
    if let Some(root) = config.paths.larp_exe.parent()
        && !root.as_os_str().is_empty()
    {
        let candidate = root.join(TITLE).join("crashes.log");
        if !paths.contains(&candidate) {
            paths.push(candidate);
        }
    }
    paths
}

fn read_regular_tail(path: &Path, max_bytes: usize) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || linked(&meta) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = meta.len();
    let max_u64 = max_bytes as u64;
    let truncated = len > max_u64;
    if truncated {
        file.seek(SeekFrom::Start(len.saturating_sub(max_u64))).ok()?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated
        && let Some(pos) = text.find('\n')
    {
        text.drain(..=pos);
    }
    Some(text)
}

fn is_launch_header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("[launcher] Play •")
        || trimmed.starts_with("[launcher] Prepare Shaders •")
        || trimmed.starts_with("Play • ")
        || trimmed.starts_with("Prepare Shaders • ")
}

fn latest_launcher_run(log_text: &str) -> &str {
    let mut last_start = None;
    let mut offset = 0usize;
    for chunk in log_text.split_inclusive('\n') {
        if is_launch_header(chunk) {
            last_start = Some(offset);
        }
        offset += chunk.len();
    }
    match last_start {
        Some(start) => &log_text[start..],
        None => log_text,
    }
}

fn latest_crashes_record(text: &str) -> &str {
    if let Some((start, _)) = text.rmatch_indices("unix time ").find(|(idx, _)| {
        *idx == 0 || text[..*idx].ends_with('\n')
    }) {
        &text[start..]
    } else {
        text
    }
}

fn run_ended_cleanly(lines: &[&str]) -> bool {
    lines.iter().rev().take(6).any(|line| {
        let trimmed = line.trim();
        trimmed == "[launcher] Play finished"
            || trimmed == "[launcher] Prepare Shaders finished"
            || trimmed == "[launcher] Game stopped"
            || trimmed == "[launcher] Operation canceled"
    })
}

fn collect_env_usernames() -> Vec<String> {
    let mut names = Vec::new();
    for key in ["USERNAME", "USER"] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if trimmed.len() >= 2 && !names.iter().any(|n: &String| n.eq_ignore_ascii_case(trimmed))
            {
                names.push(trimmed.to_owned());
            }
        }
    }
    if let Ok(profile) = env::var("USERPROFILE")
        && let Some(leaf) = Path::new(&profile).file_name().and_then(|s| s.to_str())
    {
        let trimmed = leaf.trim();
        if trimmed.len() >= 2 && !names.iter().any(|n| n.eq_ignore_ascii_case(trimmed)) {
            names.push(trimmed.to_owned());
        }
    }
    names
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn scrub_user_profile_paths(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        // Match `<Drive>:\Users\<name>`, `<Drive>:/Users/<name>`, or JSON-escaped `<Drive>:\\Users\\<name>`.
        if i + 8 < len && bytes[i].is_ascii_alphabetic() && bytes[i + 1] == b':' {
            let rest_bytes = &bytes[i + 2..];
            let matched_prefix = if rest_bytes
                .get(..9)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"\\\\users\\\\"))
            {
                Some(9usize)
            } else if rest_bytes.get(..7).is_some_and(|b| {
                b.eq_ignore_ascii_case(b"\\users\\") || b.eq_ignore_ascii_case(b"/users/")
            }) {
                Some(7usize)
            } else {
                None
            };

            if let Some(prefix_len) = matched_prefix {
                let seg_start = i + 2 + prefix_len;
                let seg_end = find_username_segment_end(input, seg_start);
                if seg_end > seg_start {
                    out.push_str(&input[i..seg_start]);
                    let segment = &input[seg_start..seg_end];
                    if segment.eq_ignore_ascii_case("<redacted>") {
                        out.push_str(segment);
                    } else {
                        out.push_str("<redacted>");
                    }
                    i = seg_end;
                    continue;
                }
            }
        }

        // Also scrub POSIX `/home/<name>` paths if present.
        if i + 6 < len
            && bytes[i..]
                .get(..6)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"/home/"))
            && (i == 0 || !is_word_byte(bytes[i - 1]))
        {
            let seg_start = i + 6;
            let seg_end = find_username_segment_end(input, seg_start);
            if seg_end > seg_start {
                out.push_str(&input[i..seg_start]);
                let segment = &input[seg_start..seg_end];
                if segment.eq_ignore_ascii_case("<redacted>") {
                    out.push_str(segment);
                } else {
                    out.push_str("<redacted>");
                }
                i = seg_end;
                continue;
            }
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn find_username_segment_end(input: &str, start: usize) -> usize {
    let tail = &input[start..];
    // Prefer stopping at a path separator when it occurs cleanly within a path component.
    let mut space_end = None;
    for (rel, ch) in tail.char_indices() {
        if matches!(ch, '\\' | '/') {
            return start + rel;
        }
        if matches!(
            ch,
            '"' | '\'' | '\r' | '\n' | '\t' | ';' | ',' | '|' | '<' | '>' | ')' | ']' | '}' | ':' | '*' | '?' | '='
        ) {
            return start + space_end.unwrap_or(rel);
        }
        if ch.is_whitespace() && space_end.is_none() {
            space_end = Some(rel);
        }
        if rel > 64 {
            return start + space_end.unwrap_or(rel);
        }
    }
    start + space_end.unwrap_or(tail.len())
}

fn replace_token_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    if needle.len() < 2 {
        return input.to_owned();
    }
    let lower_hay = input.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let hay_bytes = lower_hay.as_bytes();
    let nlen = lower_needle.len();
    if hay_bytes.len() < nlen || input.len() != lower_hay.len() {
        // Fallback for non-ASCII case changes: exact match replacement on boundaries.
        return input.replace(needle, replacement);
    }

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    let mut search = 0usize;
    while let Some(rel) = lower_hay[search..].find(&lower_needle) {
        let start = search + rel;
        let end = start + nlen;
        let before_ok = start == 0 || !is_word_byte(hay_bytes[start - 1]);
        let after_ok = end == hay_bytes.len() || !is_word_byte(hay_bytes[end]);
        if before_ok && after_ok {
            out.push_str(&input[cursor..start]);
            out.push_str(replacement);
            cursor = end;
            search = end;
        } else {
            let step = lower_hay[start..].chars().next().map_or(1, char::len_utf8);
            search = start + step;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

/// Scrubs Windows user-profile paths (`C:\Users\<name>`, `C:/Users/<name>`,
/// JSON-escaped `C:\\Users\\<name>`) and explicit/environment usernames to `<redacted>`.
pub fn redact_sensitive_text(input: &str, extra_usernames: &[&str]) -> String {
    let mut redacted = scrub_user_profile_paths(input);
    let mut usernames = collect_env_usernames();
    for extra in extra_usernames {
        let trimmed = extra.trim();
        if trimmed.len() >= 2 && !usernames.iter().any(|u| u.eq_ignore_ascii_case(trimmed)) {
            usernames.push(trimmed.to_owned());
        }
    }
    // Redact longest usernames first to avoid partial overlap.
    usernames.sort_by_key(|u| std::cmp::Reverse(u.len()));
    for user in &usernames {
        redacted = replace_token_case_insensitive(&redacted, user, "<redacted>");
    }
    redacted
}

fn sanitize_evidence_line(line: &str) -> String {
    let redacted = redact_sensitive_text(line.trim(), &[]);
    let mut clipped: String = redacted.chars().take(MAX_EVIDENCE_CHARS).collect();
    if clipped.len() < redacted.len() {
        clipped.push('…');
    }
    clipped
}

fn collect_evidence<F>(lines: &[&str], predicate: F) -> Vec<String>
where
    F: Fn(&str) -> bool,
{
    let mut matched: Vec<String> = lines
        .iter()
        .rev()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            predicate(&lower)
        })
        .map(|line| sanitize_evidence_line(line))
        .filter(|line| !line.is_empty())
        .take(MAX_EVIDENCE_LINES)
        .collect();
    matched.reverse();
    matched
}

fn is_pagefile_line(lower: &str) -> bool {
    lower.contains("os error 1455")
        || lower.contains("paging file is too small")
        || lower.contains("windows commit limit reached")
        || lower.contains("llvm error: out of memory")
}

fn is_agility_or_barriers_line(lower: &str) -> bool {
    lower.contains("887e0003")
        || lower.contains("d3d12 sdk version configuration")
        || lower.contains("enhanced barriers")
        || (lower.contains("887a0004") && (lower.contains("barrier") || lower.contains("d3d12") || lower.contains("direct3d")))
        || (lower.contains("agility sdk")
            && (lower.contains("error") || lower.contains("invalid") || lower.contains("missing") || lower.contains("failed")))
}

fn is_d3d12_device_removed_line(lower: &str) -> bool {
    lower.contains("887a0005")
        || lower.contains("887a0006")
        || lower.contains("887a0007")
        || lower.contains("dxgi_error_device_removed")
        || lower.contains("dxgi_error_device_hung")
        || lower.contains("dxgi_error_device_reset")
        || lower.contains("host gpu failure")
        || lower.contains("device removed:")
        || lower.contains("out of video memory")
        || (lower.contains("8007000e")
            && (lower.contains("vram") || lower.contains("d3d12") || lower.contains("dxgi") || lower.contains("gpu")))
}

fn is_nvidia_driver_av_line(lower: &str) -> bool {
    let has_av = lower.contains("c0000005") || lower.contains("access violation") || lower.contains("unhandled exception");
    (lower.contains("nvwgf2umx.dll") && has_av)
        || ((lower.contains("sl.interposer.dll") || lower.contains("mfgunlocker")) && has_av)
}

fn is_corrupt_archive_line(lower: &str) -> bool {
    lower.contains("archive record was all zeros on both reads")
        || lower.contains("read only zeros from a compressed archive")
        || lower.contains("could not read packs.rpf")
        || lower.contains("corrupted or truncated .rpf")
        || lower.contains("missing or corrupted appdata0.rpf")
        || lower.contains("ttdb_graphics.ttpf")
        || (lower.contains("packs.rpf")
            && (lower.contains("request failed")
                || lower.contains("invalid stored block")
                || lower.contains("corrupt")
                || lower.contains("0x8007000d")
                || lower.contains("zlib")))
}

fn is_missing_dll_or_import_line(lower: &str) -> bool {
    lower.contains("unimplemented import ")
        || lower.contains("could not resolve the import ")
        || lower.contains("c0000135")
        || lower.contains("status_dll_not_found")
        || lower.contains("the specified module could not be found")
        || lower.contains("os error 126")
        || (lower.contains(".dll")
            && (lower.contains("missing")
                || lower.contains("failed to load")
                || lower.contains("could not load")
                || lower.contains("cannot find")
                || lower.contains("not found")))
}

fn is_native_mod_fault_line(lower: &str) -> bool {
    let has_fault = lower.contains("unhandled exception")
        || lower.contains("access violation")
        || lower.contains("c0000005")
        || lower.contains("failed to load")
        || lower.contains("panic")
        || lower.contains("crash")
        || lower.contains("error");
    let mentions_mod = lower.contains("mods\\")
        || lower.contains("mods/")
        || lower.contains("vicehook")
        || lower.contains("vise\\")
        || lower.contains("vise/")
        || lower.contains("plugins\\")
        || lower.contains("plugins/")
        || lower.contains(".asi")
        || lower.contains("native mod");
    has_fault && mentions_mod
}

fn is_foreign_shader_line(lower: &str) -> bool {
    lower.contains("foreign file(s) in shader-replace")
        || lower.contains("victory / revictory shader pack")
        || lower.contains("missing 'shader-replace' folder")
        || lower.contains("configured shader-replace folder does not exist")
        || (lower.contains("shader-replace") && (lower.contains("foreign") || lower.contains("error") || lower.contains("failed")))
}

fn is_generic_crash_line(lower: &str) -> bool {
    lower.contains("unhandled exception ")
        || lower.contains("panicked at ")
        || lower.contains("ended unexpectedly")
        || lower.contains("stopped unexpectedly")
        || lower.contains("30-second hang watchdog")
        || lower.contains("shader preparation crashed")
        || lower.contains("c0000005")
        || lower.contains("c0000409")
        || lower.contains("c000001d")
        || lower.contains("e06d7363")
        || lower.contains("80000003")
        || (lower.contains("ended with exit code ") && !lower.contains("exit code 0"))
}

fn check_foreign_shaders_on_disk(config: &Config) -> Option<usize> {
    let root = config.paths.larp_exe.parent()?;
    let dir = pcsetup::resolve_shader_replace_dir(config, root)?;
    let audit = pcsetup::audit_shader_replace(&dir);
    (!audit.foreign_files.is_empty()).then_some(audit.foreign_files.len())
}

/// Analyzes recent `launcher.log` and runtime `crashes.log` output to identify
/// the most likely root cause and actionable fixes.
pub fn analyze_last_crash(base: &Path, config: &Config) -> CrashAnalysis {
    let log_file = launcher_log_path(base);
    let launcher_tail = read_regular_tail(&log_file, MAX_LOG_TAIL_BYTES);
    let crashes_candidate = crashes_log_candidates(base, config)
        .into_iter()
        .find_map(|p| read_regular_tail(&p, MAX_CRASH_LOG_TAIL_BYTES).map(|txt| (p, txt)));

    if launcher_tail.as_deref().is_none_or(|t| t.trim().is_empty()) && crashes_candidate.is_none() {
        return CrashAnalysis {
            severity: "ok".into(),
            code: "no_logs".into(),
            title: "No crash logs found".into(),
            summary: "No launcher or runtime crash logs exist yet. Launch Absinth and re-run the analyzer if you encounter an error.".into(),
            evidence: Vec::new(),
            recommendations: vec![
                "Start the game normally; launcher output is saved automatically to logs/launcher.log.".into(),
            ],
            quick_action: None,
            log_path: None,
        };
    }

    let primary_log_path = if launcher_tail.is_some() {
        Some(redact_sensitive_text(&log_file.display().to_string(), &[]))
    } else {
        crashes_candidate
            .as_ref()
            .map(|(p, _)| redact_sensitive_text(&p.display().to_string(), &[]))
    };

    let latest_run = launcher_tail
        .as_deref()
        .map(latest_launcher_run)
        .unwrap_or_default();
    let run_lines: Vec<&str> = latest_run.lines().collect();
    let ended_cleanly = !run_lines.is_empty() && run_ended_cleanly(&run_lines);

    // Combine with the latest crashes.log record only when launcher.log is missing
    // or did not finish cleanly (avoiding false positives from older historical crashes).
    let mut combined_text = latest_run.to_owned();
    if !ended_cleanly
        && let Some((_, ref crash_txt)) = crashes_candidate
    {
        let record = latest_crashes_record(crash_txt);
        if !record.trim().is_empty() {
            if !combined_text.is_empty() {
                combined_text.push('\n');
            }
            combined_text.push_str(record);
        }
    }

    let lines: Vec<&str> = combined_text.lines().collect();

    // 1. Pagefile / Windows commit limit (os error 1455)
    let ev = collect_evidence(&lines, is_pagefile_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "pagefile_commit_limit".into(),
            title: "Windows virtual memory (pagefile) exhausted".into(),
            summary: "Windows ran out of commit memory (os error 1455 / pagefile too small) while loading the game or compiling shaders.".into(),
            evidence: ev,
            recommendations: vec![
                "Open PC Setup and set your Windows pagefile to System Managed with at least 20 GB free on your system drive.".into(),
                "Close memory-heavy background apps (web browsers, editors, recording software) before launching.".into(),
                "Restart Windows after changing pagefile settings so the new limit takes effect.".into(),
            ],
            quick_action: Some("notice-open-setup".into()),
            log_path: primary_log_path,
        };
    }

    // 2. Missing Direct3D 12 enhanced barriers / Agility SDK (0x887E0003 / 0x887A0004)
    let ev = collect_evidence(&lines, is_agility_or_barriers_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "d3d12_agility_or_barriers".into(),
            title: "Direct3D 12 Agility SDK or Enhanced Barriers missing".into(),
            summary: "Absinth could not initialize Direct3D 12 due to an invalid Agility SDK setup (0x887E0003) or missing Enhanced Barriers support (0x887A0004).".into(),
            evidence: ev,
            recommendations: vec![
                "Open Runtimes and install or verify Direct3D 12 Agility SDK (D3D12/D3D12Core.dll).".into(),
                "Update your GPU driver and Windows to a version supporting Direct3D 12 Enhanced Barriers.".into(),
                "Keep the D3D12 folder next to absinth.exe when running from an extracted archive.".into(),
            ],
            quick_action: Some("notice-open-runtimes".into()),
            log_path: primary_log_path,
        };
    }

    // 3. VRAM exhaustion / D3D12 device removed (0x887A0005 / 0x887A0006 / 0x887A0007)
    let ev = collect_evidence(&lines, is_d3d12_device_removed_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "d3d12_device_removed".into(),
            title: "GPU device removed or VRAM exhausted (D3D12)".into(),
            summary: "The Direct3D 12 graphics device reset, hung, or ran out of video memory (0x887A0005 / 0x887A0006 / 0x887A0007).".into(),
            evidence: ev,
            recommendations: vec![
                "Use the Series S console profile or lower Texture Detail (−1 or −2 levels) in Graphics Settings.".into(),
                "Close VRAM-heavy background apps and overlays before launching.".into(),
                "Update your GPU driver, reset GPU overclocks, and try disabling Async Compute in Advanced Settings.".into(),
            ],
            quick_action: Some("notice-open-graphics".into()),
            log_path: primary_log_path,
        };
    }

    // 4. NVIDIA driver nvwgf2umx.dll access violation (0xC0000005)
    let ev = collect_evidence(&lines, is_nvidia_driver_av_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "nvidia_driver_av".into(),
            title: "NVIDIA driver access violation (nvwgf2umx.dll)".into(),
            summary: "An access violation (0xC0000005) occurred inside the NVIDIA Direct3D 12 driver or Frame Generation stack.".into(),
            evidence: ev,
            recommendations: vec![
                "Update or clean-reinstall your NVIDIA graphics driver.".into(),
                "Try turning off Frame Generation and Built-in MFG-Unlocker in Graphics / Upscaling Settings.".into(),
                "Ensure the NVIDIA shader heap profile is applied in PC Setup and disable unstable GPU overclocks.".into(),
            ],
            quick_action: Some("notice-open-graphics".into()),
            log_path: primary_log_path,
        };
    }

    // 5. Zero-filled archive read / corrupt packs.rpf
    let ev = collect_evidence(&lines, is_corrupt_archive_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "corrupt_archive".into(),
            title: "Corrupt or zero-filled game archive (.rpf)".into(),
            summary: "The game read zero-filled or invalid compressed data from a game archive such as packs.rpf.".into(),
            evidence: ev,
            recommendations: vec![
                "Verify or re-copy your game files (especially packs.rpf and other .rpf/.ttpf archives) from a clean source.".into(),
                "Check the storage drive for I/O errors or disk health issues.".into(),
                "Open PC Setup to verify your game folder and archive integrity.".into(),
            ],
            quick_action: Some("notice-open-setup".into()),
            log_path: primary_log_path,
        };
    }

    // 6. Missing DLL / fatal import error
    let ev = collect_evidence(&lines, is_missing_dll_or_import_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "missing_dll_or_import".into(),
            title: "Missing DLL or fatal import error".into(),
            summary: "A required DLL was missing or could not be loaded, or an unresolved import trapped the game.".into(),
            evidence: ev,
            recommendations: vec![
                "Open Runtimes and install or verify all required runtime packages (Agility SDK, SDL3, upscalers).".into(),
                "Extract the entire Absinth release archive into one folder so bundled DLLs remain beside absinth.exe.".into(),
                "Confirm your game build matches the supported version.".into(),
            ],
            quick_action: Some("notice-open-runtimes".into()),
            log_path: primary_log_path,
        };
    }

    // 7a. Native mod or plugin fault
    let ev = collect_evidence(&lines, is_native_mod_fault_line);
    if !ev.is_empty() {
        return CrashAnalysis {
            severity: "error".into(),
            code: "native_mod_fault".into(),
            title: "Native mod or plugin fault detected".into(),
            summary: "The latest log points to a crash or load error inside a native mod, VISE plugin, or script loader.".into(),
            evidence: ev,
            recommendations: vec![
                "Open the Mods tab and temporarily disable native mods or recently added plugins.".into(),
                "Check for conflicting mod filenames or outdated .asi / .dll plugins.".into(),
                "Switch to the Vanilla mod profile to confirm the base game launches cleanly.".into(),
            ],
            quick_action: Some("open-mods".into()),
            log_path: primary_log_path,
        };
    }

    // 7b. Foreign shader-replace pack fault or warning
    let generic_ev = collect_evidence(&lines, is_generic_crash_line);
    let shader_ev = collect_evidence(&lines, is_foreign_shader_line);
    if !shader_ev.is_empty() {
        let severity = if !ended_cleanly && !generic_ev.is_empty() {
            "error"
        } else {
            "warn"
        };
        let mut combined_ev = shader_ev;
        for line in generic_ev.into_iter().take(2) {
            if combined_ev.len() < MAX_EVIDENCE_LINES && !combined_ev.contains(&line) {
                combined_ev.push(line);
            }
        }
        return CrashAnalysis {
            severity: severity.into(),
            code: "foreign_shader_replace".into(),
            title: "Foreign shader-replace files detected".into(),
            summary: "Foreign shader packs or a missing shader-replace folder were reported and can cause missing pipelines, black worlds, or crashes.".into(),
            evidence: combined_ev,
            recommendations: vec![
                "Open PC Setup and run Remove foreign shaders to restore clean shader replacements.".into(),
                "Avoid mixing third-party Victory / ReVictory shader packs into Absinth's shader-replace folder.".into(),
                "Re-extract the bundled shader-replace folder next to absinth.exe if files are missing.".into(),
            ],
            quick_action: Some("notice-open-setup".into()),
            log_path: primary_log_path,
        };
    }

    // 8. Generic unclassified crash (also note foreign shaders on disk if present!)
    if !generic_ev.is_empty() && !ended_cleanly {
        if let Some(foreign_count) = check_foreign_shaders_on_disk(config) {
            return CrashAnalysis {
                severity: "error".into(),
                code: "foreign_shader_replace".into(),
                title: "Crash alongside foreign shader-replace files".into(),
                summary: format!(
                    "The latest session crashed and {foreign_count} foreign file(s) were found inside shader-replace."
                ),
                evidence: generic_ev,
                recommendations: vec![
                    "Open PC Setup and remove foreign shader files, then re-test.".into(),
                    "Disable native mods in the Mods tab if the issue persists.".into(),
                    "Export a Support Bundle to share redacted logs for further investigation.".into(),
                ],
                quick_action: Some("notice-open-setup".into()),
                log_path: primary_log_path,
            };
        }
        return CrashAnalysis {
            severity: "error".into(),
            code: "unclassified_crash".into(),
            title: "Unclassified crash detected".into(),
            summary: "The latest run exited abnormally without matching a single known hardware, archive, or driver signature.".into(),
            evidence: generic_ev,
            recommendations: vec![
                "Export an anonymized Support Bundle and attach it when asking for help.".into(),
                "Try launching once with native mods disabled in the Mods tab.".into(),
                "Enable GPU crash details in Settings -> Advanced if the game freezes or resets.".into(),
            ],
            quick_action: Some("open-mods".into()),
            log_path: primary_log_path,
        };
    }

    // 9. Clean healthy state
    CrashAnalysis {
        severity: "ok".into(),
        code: "healthy".into(),
        title: "No crash detected".into(),
        summary: "Your latest Absinth log looks healthy with no fatal D3D12, memory, driver, archive, or mod errors detected.".into(),
        evidence: Vec::new(),
        recommendations: vec![
            "If you encounter a crash in a future session, click Analyze Last Crash right after the game closes.".into(),
        ],
        quick_action: None,
        log_path: primary_log_path,
    }
}

fn validate_bundle_destination(destination: &Path) -> Result<()> {
    config::absolute(destination)?;
    ensure!(
        destination
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
        "Support bundle destination must be a .zip file"
    );
    ensure!(
        !config::is_in_source_tree(destination),
        "Choose a destination outside the LARP source tree"
    );
    let parent = destination
        .parent()
        .context("Support bundle destination must have a parent folder")?;
    config::writable_dir(parent)?;
    if let Ok(meta) = fs::symlink_metadata(parent) {
        ensure!(
            !linked(&meta),
            "Refusing to write into a symlink or reparse point folder"
        );
    }
    match fs::symlink_metadata(destination) {
        Ok(meta) => {
            ensure!(
                !linked(&meta),
                "Refusing to overwrite a symlink or reparse point"
            );
            ensure!(
                !meta.is_dir(),
                "Support bundle destination {} is a directory",
                destination.display()
            );
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("Checking {}", destination.display())),
    }
    Ok(())
}

fn build_sanitized_config_json(config: &Config) -> Result<String> {
    let mut sanitized = config.clone();
    // Redact peer IP/hostname unless loopback, redact player display name, and strip custom env values.
    let addr = sanitized.launch.coop_addr.trim();
    if !addr.is_empty() && addr != "127.0.0.1" && !addr.eq_ignore_ascii_case("localhost") {
        sanitized.launch.coop_addr = "<redacted>".into();
    }
    if !sanitized.launch.coop_name.trim().is_empty() {
        sanitized.launch.coop_name = "<redacted>".into();
    }
    sanitized.launch.custom_env = sanitized
        .launch
        .custom_env
        .iter()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                "# <redacted>".into()
            } else if let Some((k, _)) = trimmed.split_once('=') {
                format!("{}=<redacted>", k.trim())
            } else {
                "<redacted>".into()
            }
        })
        .collect();

    let payload = serde_json::json!({
        "appVersion": updater::CURRENT_VERSION,
        "exportedAt": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        "config": sanitized,
    });
    let pretty = serde_json::to_string_pretty(&payload)?;
    let mut text = redact_sensitive_text(&pretty, &[]);
    text.push('\n');
    Ok(text)
}

fn build_session_summary_json(base: &Path, config: &Config) -> Result<String> {
    let records = session_history::load_for(&config.paths.data_dir, base).unwrap_or_default();
    let session_count = records.len();
    let total_duration_secs: u64 = records.iter().map(|r| r.duration_secs).sum();
    let fps_samples: Vec<f64> = records
        .iter()
        .map(|r| r.avg_fps)
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .collect();
    let avg_fps_mean = if fps_samples.is_empty() {
        None
    } else {
        Some((fps_samples.iter().sum::<f64>() / fps_samples.len() as f64 * 100.0).round() / 100.0)
    };
    let best_avg_fps = fps_samples
        .iter()
        .copied()
        .reduce(f64::max)
        .map(|v| (v * 100.0).round() / 100.0);

    let recent: Vec<serde_json::Value> = records
        .iter()
        .take(MAX_SUMMARY_SESSIONS)
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "startedAt": r.started_at,
                "endedAt": r.ended_at,
                "durationSecs": r.duration_secs,
                "frames": r.frames,
                "avgFps": r.avg_fps,
                "avgFrameMs": r.avg_frame_ms,
                "low1Fps": r.low_1_fps,
                "low01Fps": r.low_01_fps,
                "p95Ms": r.p95_ms,
                "p99Ms": r.p99_ms,
                "hitchCount": r.hitch_count,
                "vramPeakMb": r.vram_peak_mb,
                "timelineSamples": r.timeline.len(),
                "settings": r.settings,
            })
        })
        .collect();

    let payload = serde_json::json!({
        "sessionCount": session_count,
        "totalDurationSecs": total_duration_secs,
        "avgFpsMean": avg_fps_mean,
        "bestAvgFps": best_avg_fps,
        "recentSessions": recent,
    });
    let pretty = serde_json::to_string_pretty(&payload)?;
    let mut text = redact_sensitive_text(&pretty, &[]);
    text.push('\n');
    Ok(text)
}

fn cap_tail_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let slice = &text[start..];
    if let Some(nl) = slice.find('\n') {
        &slice[nl + 1..]
    } else {
        slice
    }
}

fn write_zip_text_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    opts: SimpleFileOptions,
    included_files: &mut Vec<String>,
    name: &str,
    content: &str,
) -> Result<()> {
    writer
        .start_file(name, opts)
        .with_context(|| format!("Adding {name} to support bundle"))?;
    writer
        .write_all(content.as_bytes())
        .with_context(|| format!("Writing {name} to support bundle"))?;
    included_files.push(name.to_owned());
    Ok(())
}

/// Builds a privacy-redacted ZIP support bundle containing anonymized
/// `launcher.log` (tail <= 512 KB), `settings.ini` (if present), sanitized
/// `launcher-config.json`, `session-history-summary.json`, `diagnosis.json`,
/// and `crashes.log` (if present).
pub fn export_support_bundle(
    base: &Path,
    config: &Config,
    destination: &Path,
) -> Result<SupportBundleResult> {
    validate_bundle_destination(destination)?;

    let analysis = analyze_last_crash(base, config);
    let diagnosis_json = {
        let mut s = redact_sensitive_text(&serde_json::to_string_pretty(&analysis)?, &[]);
        s.push('\n');
        s
    };
    let config_json = build_sanitized_config_json(config)?;
    let session_summary_json = build_session_summary_json(base, config)?;

    let launcher_log = read_regular_tail(&launcher_log_path(base), MAX_LOG_TAIL_BYTES)
        .map(|raw| {
            let scrubbed = redact_sensitive_text(&raw, &[]);
            cap_tail_utf8(&scrubbed, MAX_LOG_TAIL_BYTES).to_owned()
        });

    let data_dir = effective_data_dir(base, config);
    let settings_ini_path = settings::path(&data_dir);
    let settings_ini = read_regular_tail(&settings_ini_path, MAX_LOG_TAIL_BYTES)
        .map(|raw| redact_sensitive_text(&raw, &[]));

    let crashes_log = crashes_log_candidates(base, config)
        .into_iter()
        .find_map(|p| read_regular_tail(&p, MAX_CRASH_LOG_TAIL_BYTES))
        .map(|raw| {
            let scrubbed = redact_sensitive_text(&raw, &[]);
            cap_tail_utf8(&scrubbed, MAX_CRASH_LOG_TAIL_BYTES).to_owned()
        });

    let parent = destination
        .parent()
        .context("Support bundle destination must have a parent folder")?;
    fs::create_dir_all(parent).with_context(|| format!("Creating {}", parent.display()))?;

    let mut included_files = Vec::new();
    let mut temp = tempfile::Builder::new()
        .prefix(".absinth-support-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    {
        let mut writer = ZipWriter::new(temp.as_file_mut());
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        write_zip_text_entry(&mut writer, opts, &mut included_files, "diagnosis.json", &diagnosis_json)?;
        write_zip_text_entry(&mut writer, opts, &mut included_files, "launcher-config.json", &config_json)?;
        write_zip_text_entry(
            &mut writer,
            opts,
            &mut included_files,
            "session-history-summary.json",
            &session_summary_json,
        )?;
        if let Some(ref log) = launcher_log {
            write_zip_text_entry(&mut writer, opts, &mut included_files, "launcher.log", log)?;
        }
        if let Some(ref ini) = settings_ini {
            write_zip_text_entry(&mut writer, opts, &mut included_files, "settings.ini", ini)?;
        }
        if let Some(ref crash) = crashes_log {
            write_zip_text_entry(&mut writer, opts, &mut included_files, "crashes.log", crash)?;
        }
        writer.finish().context("Finalizing support bundle ZIP")?;
    }

    temp.as_file().sync_all()?;
    temp.persist(destination)
        .with_context(|| format!("Saving support bundle {}", destination.display()))?;

    let size_bytes = fs::metadata(destination)
        .with_context(|| format!("Inspecting {}", destination.display()))?
        .len();

    Ok(SupportBundleResult {
        destination: destination.to_owned(),
        size_bytes,
        included_files,
        diagnosis_code: analysis.code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::ZipArchive;

    fn write_log(base: &Path, content: &str) {
        let log = launcher_log_path(base);
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(log, content).unwrap();
    }

    #[test]
    fn detects_all_known_crash_signatures_and_healthy_states() {
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] larp: host GPU failure: WaitForFence; device removed: DXGI_ERROR_DEVICE_HUNG (0x887A0006)\n[launcher] GPU failure (0x887A0005).",
                "d3d12_device_removed",
                "error",
                Some("notice-open-graphics"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] larp: Windows commit limit reached (os error 1455): The paging file is too small for this operation to complete.",
                "pagefile_commit_limit",
                "error",
                Some("notice-open-setup"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] larp: unhandled exception 0xc0000005 at nvwgf2umx.dll+0xb0b8ec (read 0x1a9: nothing mapped there)\n[stderr] larp: unhandled exception 0x80000003 at larp-image-b99f876b74d4a77f.dll+0x22106e0",
                "nvidia_driver_av",
                "error",
                Some("notice-open-graphics"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] larp: unimplemented import kernelbase.dll!FooBarEx called\n[launcher] Play ended with exit code -1073740791 (0xc0000409)",
                "missing_dll_or_import",
                "error",
                Some("notice-open-runtimes"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] WARN larp_hle::modules::dstorage: dstorage: request failed: zlib (archive record was all zeros on both reads) options=0x1 archive=\"packs.rpf\" offset=1024 hr=0x8007000d",
                "corrupt_archive",
                "error",
                Some("notice-open-setup"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] Error: The D3D12 SDK version configuration of the host exe is invalid. (0x887E0003)",
                "d3d12_agility_or_barriers",
                "error",
                Some("notice-open-runtimes"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] Error: Absinth requires Direct3D 12 enhanced barriers (0x887A0004).",
                "d3d12_agility_or_barriers",
                "error",
                Some("notice-open-runtimes"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stderr] larp: unhandled exception 0xc0000005 at mods/custom_trainer.asi+0x4410",
                "native_mod_fault",
                "error",
                Some("open-mods"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[launcher] Warning: found 3 foreign file(s) in shader-replace (Victory / ReVictory shader pack detected)\n[launcher] Play finished",
                "foreign_shader_replace",
                "warn",
                Some("notice-open-setup"),
            ),
            (
                "[launcher] Play • C:\\Absinth\\absinth.exe\n[stdout] session started\n[launcher] Play finished",
                "healthy",
                "ok",
                None,
            ),
        ];

        for (log_text, expected_code, expected_severity, expected_action) in cases {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path().join("base");
            let cfg = Config {
                paths: config::Paths {
                    data_dir: temp.path().join("data"),
                    ..Default::default()
                },
                ..Default::default()
            };
            write_log(&base, log_text);

            let analysis = analyze_last_crash(&base, &cfg);
            assert_eq!(analysis.code, *expected_code, "log:\n{log_text}");
            assert_eq!(analysis.severity, *expected_severity, "log:\n{log_text}");
            assert_eq!(
                analysis.quick_action.as_deref(),
                *expected_action,
                "log:\n{log_text}"
            );
            assert!(
                !analysis.title.contains("VODKA") && !analysis.summary.contains("VODKA"),
                "must not leak VODKA branding"
            );
            if *expected_severity != "ok" {
                assert!(!analysis.evidence.is_empty(), "expected evidence for {expected_code}");
            }
        }
    }

    #[test]
    fn clean_latest_run_overrides_older_crash_in_same_launcher_log() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("base");
        let cfg = Config {
            paths: config::Paths {
                data_dir: temp.path().join("data"),
                ..Default::default()
            },
            ..Default::default()
        };

        let log = concat!(
            "[launcher] Play • C:\\Absinth\\absinth.exe\n",
            "[stderr] larp: host GPU failure: device removed (0x887A0005)\n",
            "[launcher] GPU failure (0x887A0005).\n",
            "[launcher] Play • C:\\Absinth\\absinth.exe\n",
            "[stdout] All good\n",
            "[launcher] Play finished\n",
        );
        write_log(&base, log);

        let analysis = analyze_last_crash(&base, &cfg);
        assert_eq!(analysis.severity, "ok");
        assert_eq!(analysis.code, "healthy");
    }

    #[test]
    fn no_logs_returns_ok_healthy_state() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("empty_base");
        let cfg = Config {
            paths: config::Paths {
                data_dir: temp.path().join("empty_data"),
                ..Default::default()
            },
            ..Default::default()
        };

        let analysis = analyze_last_crash(&base, &cfg);
        assert_eq!(analysis.severity, "ok");
        assert_eq!(analysis.code, "no_logs");
        assert!(analysis.log_path.is_none());
    }

    #[test]
    fn redacts_windows_user_paths_json_paths_and_usernames() {
        let raw = concat!(
            "Opening C:\\Users\\Alice\\Documents\\Absinth\\file.log\n",
            "JSON path: \"C:\\\\Users\\\\Bob Smith\\\\AppData\\\\Roaming\\\\app\"\n",
            "Slash path: D:/Users/charlie/Games/GTA6\n",
            "Token user: secretuser on DESKTOP\\secretuser (starting normally)\n",
        );
        let scrubbed = redact_sensitive_text(raw, &["secretuser", "art"]);
        assert!(scrubbed.contains("C:\\Users\\<redacted>\\Documents\\Absinth\\file.log"));
        assert!(scrubbed.contains("\"C:\\\\Users\\\\<redacted>\\\\AppData\\\\Roaming\\\\app\""));
        assert!(scrubbed.contains("D:/Users/<redacted>/Games/GTA6"));
        assert!(scrubbed.contains("Token user: <redacted> on DESKTOP\\<redacted>"));
        // Word boundary check: "art" must NOT corrupt "starting".
        assert!(scrubbed.contains("(starting normally)"));
        assert!(!scrubbed.contains("Alice"));
        assert!(!scrubbed.contains("Bob Smith"));
        assert!(!scrubbed.contains("charlie"));
        assert!(!scrubbed.contains("secretuser"));
    }

    #[test]
    fn export_support_bundle_creates_anonymized_zip_and_caps_log_tail() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("base");
        let data = temp.path().join("data");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&data).unwrap();

        let mut cfg = Config::default();
        cfg.paths.data_dir = data.clone();
        cfg.paths.game_dir = PathBuf::from(r"C:\Users\TestUser42\Games\GTA6");
        cfg.paths.larp_exe = PathBuf::from(r"C:\Users\TestUser42\Absinth\absinth.exe");
        cfg.launch.coop_addr = "203.0.113.77".into();
        cfg.launch.coop_name = "PrivatePlayer".into();
        cfg.launch.custom_env = vec!["MY_SECRET_TOKEN=super-secret-value".into()];

        settings::atomic_write(
            &settings::path(&data),
            b"[picture]\nframe_rate = 60\n; C:\\Users\\TestUser42\\note\n",
        )
        .unwrap();

        // Write a > 600 KiB log to verify tail truncation <= 512 KiB and path scrubbing.
        let mut big_log = String::new();
        let filler = "[stdout] normal frame line for C:\\Users\\TestUser42\\Documents\\save\n";
        while big_log.len() < 600 * 1024 {
            big_log.push_str(filler);
        }
        big_log.push_str(
            "[launcher] Play • C:\\Users\\TestUser42\\Absinth\\absinth.exe\n\
             [stderr] larp: host GPU failure: device removed: DXGI_ERROR_DEVICE_REMOVED (0x887A0005)\n",
        );
        write_log(&base, &big_log);

        let dest = temp.path().join("absinth-support-bundle.zip");
        let result = export_support_bundle(&base, &cfg, &dest).unwrap();
        assert_eq!(result.destination, dest);
        assert!(result.size_bytes > 0);
        assert_eq!(result.diagnosis_code, "d3d12_device_removed");
        for expected in [
            "diagnosis.json",
            "launcher-config.json",
            "session-history-summary.json",
            "launcher.log",
            "settings.ini",
        ] {
            assert!(
                result.included_files.iter().any(|f| f == expected),
                "missing {expected} in {:?}",
                result.included_files
            );
        }

        let mut archive = ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut read_entry = |name: &str| -> String {
            let mut f = archive.by_name(name).unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            s
        };

        let log_entry = read_entry("launcher.log");
        assert!(
            log_entry.len() <= MAX_LOG_TAIL_BYTES,
            "launcher.log must stay <= 512 KiB tail (got {})",
            log_entry.len()
        );
        assert!(!log_entry.contains("TestUser42"));
        assert!(log_entry.contains("C:\\Users\\<redacted>\\"));

        let cfg_entry = read_entry("launcher-config.json");
        assert!(!cfg_entry.contains("TestUser42"));
        assert!(!cfg_entry.contains("203.0.113.77"));
        assert!(!cfg_entry.contains("PrivatePlayer"));
        assert!(!cfg_entry.contains("super-secret-value"));
        assert!(cfg_entry.contains("MY_SECRET_TOKEN=<redacted>"));

        let ini_entry = read_entry("settings.ini");
        assert!(!ini_entry.contains("TestUser42"));
        assert!(ini_entry.contains("frame_rate = 60"));

        let diag_entry = read_entry("diagnosis.json");
        let parsed: CrashAnalysis = serde_json::from_str(&diag_entry).unwrap();
        assert_eq!(parsed.code, "d3d12_device_removed");
        assert!(!diag_entry.contains("TestUser42"));
    }
}
