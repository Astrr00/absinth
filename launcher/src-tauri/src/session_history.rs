use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    config::{self, Config},
    graphics_profiles,
    playtime::MIN_SESSION_SECS,
    save_import::{TITLE, linked},
    settings::{self, DEFAULT, atomic_write},
};

pub const MAX_RECORDS: usize = 100;
pub const MAX_TIMELINE_SAMPLES: usize = 120;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionSample {
    pub t_sec: u64,
    pub fps: f64,
    pub frame_ms: f64,
    pub vram_mb: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionSettingsSnapshot {
    pub console: String,
    pub resolution: String,
    pub ultrawide: bool,
    pub upscaler: String,
    pub upscaler_mode: String,
    pub frame_generation: String,
    pub display_sync: String,
    pub texture_detail: String,
    pub profile_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionRecord {
    pub id: String,
    pub pid: u32,
    pub started_at: u64,
    pub ended_at: u64,
    pub duration_secs: u64,
    pub frames: u64,
    pub avg_fps: f64,
    pub avg_frame_ms: Option<f64>,
    pub low_1_fps: Option<f64>,
    pub low_01_fps: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p95_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub p99_fps: Option<f64>,
    pub hitch_count: u64,
    pub vram_peak_mb: Option<u64>,
    pub settings: SessionSettingsSnapshot,
    #[serde(default)]
    pub timeline: Vec<SessionSample>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SessionLatest {
    pid: u32,
    started_at: u64,
    ended_at: Option<u64>,
    duration_secs: Option<u64>,
    frames: u64,
    total_us: Option<u64>,
    avg_fps: f64,
    avg_frame_ms: Option<f64>,
    low_1_fps: Option<f64>,
    low_01_fps: Option<f64>,
    p95_ms: Option<f64>,
    p95_fps: Option<f64>,
    p99_ms: Option<f64>,
    p99_fps: Option<f64>,
    hitch_count: u64,
    vram_peak_mb: Option<u64>,
    vram_peak_bytes: Option<u64>,
    #[serde(default)]
    timeline: Vec<SessionSample>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedPerfMetrics {
    pub frames: u64,
    pub duration_secs: Option<u64>,
    pub avg_fps: f64,
    pub avg_frame_ms: Option<f64>,
    pub low_1_fps: Option<f64>,
    pub low_01_fps: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p95_fps: Option<f64>,
    pub p99_ms: Option<f64>,
    pub p99_fps: Option<f64>,
    pub hitch_count: u64,
    pub vram_peak_mb: Option<u64>,
    pub timeline: Vec<SessionSample>,
}

#[derive(Default)]
pub struct StdoutPerfCollector {
    session_perf: Option<ParsedPerfMetrics>,
    interval_frames: u64,
    interval_total_us: u64,
    p95_weighted_sum: f64,
    p95_weight: u64,
    p99_weighted_sum: f64,
    p99_weight: u64,
    hitch_lines: u64,
}

impl StdoutPerfCollector {
    pub fn observe_line(&mut self, line: &str, expected_pid: u32) {
        if let Some(parsed) = parse_session_perf_line(line, Some(expected_pid)) {
            self.session_perf = Some(parsed);
            return;
        }
        if let Some(window) = parse_intervals_line(line) {
            self.interval_frames = self.interval_frames.saturating_add(window.frames);
            self.interval_total_us = self.interval_total_us.saturating_add(window.total_us);
            if let Some(p95) = window.p95_ms {
                self.p95_weighted_sum += p95 * (window.frames as f64);
                self.p95_weight = self.p95_weight.saturating_add(window.frames);
            }
            if let Some(p99) = window.p99_ms {
                self.p99_weighted_sum += p99 * (window.frames as f64);
                self.p99_weight = self.p99_weight.saturating_add(window.frames);
            }
            return;
        }
        if line.to_ascii_lowercase().contains("hitch: frame interval exceeded threshold") {
            self.hitch_lines = self.hitch_lines.saturating_add(1);
        }
    }

    pub fn into_metrics(self) -> Option<ParsedPerfMetrics> {
        if let Some(mut perf) = self.session_perf {
            if perf.hitch_count == 0 && self.hitch_lines > 0 {
                perf.hitch_count = self.hitch_lines;
            }
            return Some(perf);
        }
        if self.interval_frames > 0 && self.interval_total_us > 0 {
            let frames = self.interval_frames;
            let total_us = self.interval_total_us;
            let avg_frame_ms = (total_us as f64) / (frames as f64) / 1000.0;
            let avg_fps = (frames as f64) * 1_000_000.0 / (total_us as f64);
            let p95_ms = (self.p95_weight > 0).then(|| self.p95_weighted_sum / (self.p95_weight as f64));
            let p99_ms = (self.p99_weight > 0).then(|| self.p99_weighted_sum / (self.p99_weight as f64));
            return Some(ParsedPerfMetrics {
                frames,
                duration_secs: Some(total_us / 1_000_000),
                avg_fps: finite_or_zero(avg_fps),
                avg_frame_ms: finite_pos(Some(avg_frame_ms)),
                low_1_fps: None,
                low_01_fps: None,
                p95_ms: finite_pos(p95_ms),
                p95_fps: finite_pos(p95_ms).map(|ms| 1000.0 / ms),
                p99_ms: finite_pos(p99_ms),
                p99_fps: finite_pos(p99_ms).map(|ms| 1000.0 / ms),
                hitch_count: self.hitch_lines,
                vram_peak_mb: None,
                timeline: Vec::new(),
            });
        }
        (self.hitch_lines > 0).then(|| ParsedPerfMetrics {
            hitch_count: self.hitch_lines,
            ..Default::default()
        })
    }
}

struct IntervalsWindow {
    frames: u64,
    p95_ms: Option<f64>,
    p99_ms: Option<f64>,
    total_us: u64,
}

fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() && v >= 0.0 { v } else { 0.0 }
}

fn finite_pos(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x > 0.0)
}

fn parse_opt_f64(raw: &str) -> Option<f64> {
    let val = raw.parse::<f64>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val)
}

pub fn parse_session_perf_line(line: &str, expected_pid: Option<u32>) -> Option<ParsedPerfMetrics> {
    let idx = line.find("session_perf")?;
    let after = &line[idx + "session_perf".len()..];
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    let mut pid: Option<u32> = None;
    let mut frames: Option<u64> = None;
    let mut duration_secs: Option<u64> = None;
    let mut avg_fps: f64 = 0.0;
    let mut avg_frame_ms: Option<f64> = None;
    let mut low_1_fps: Option<f64> = None;
    let mut low_01_fps: Option<f64> = None;
    let mut p95_ms: Option<f64> = None;
    let mut p95_fps: Option<f64> = None;
    let mut p99_ms: Option<f64> = None;
    let mut p99_fps: Option<f64> = None;
    let mut hitch_count: u64 = 0;
    let mut vram_peak_mb: Option<u64> = None;

    for token in after.split_whitespace() {
        let Some((key, val)) = token.split_once('=') else {
            continue;
        };
        match key {
            "pid" => pid = val.parse::<u32>().ok(),
            "frames" => frames = val.parse::<u64>().ok(),
            "duration_secs" => duration_secs = val.parse::<u64>().ok(),
            "avg_fps" => avg_fps = val.parse::<f64>().ok().map_or(0.0, finite_or_zero),
            "avg_frame_ms" => avg_frame_ms = parse_opt_f64(val),
            "low1_fps" => low_1_fps = parse_opt_f64(val),
            "low01_fps" => low_01_fps = parse_opt_f64(val),
            "p95_ms" => p95_ms = parse_opt_f64(val),
            "p95_fps" => p95_fps = parse_opt_f64(val),
            "p99_ms" => p99_ms = parse_opt_f64(val),
            "p99_fps" => p99_fps = parse_opt_f64(val),
            "hitches" | "hitch_count" => hitch_count = val.parse::<u64>().unwrap_or(0),
            "vram_peak_mb" => vram_peak_mb = val.parse::<u64>().ok(),
            _ => {}
        }
    }

    if let (Some(want), Some(got)) = (expected_pid, pid)
        && want != got
    {
        return None;
    }
    let frames = frames?;
    if avg_frame_ms.is_none() && avg_fps > 0.0 {
        avg_frame_ms = Some(1000.0 / avg_fps);
    }
    if p95_fps.is_none()
        && let Some(ms) = p95_ms
    {
        p95_fps = Some(1000.0 / ms);
    }
    if p99_fps.is_none()
        && let Some(ms) = p99_ms
    {
        p99_fps = Some(1000.0 / ms);
    }

    Some(ParsedPerfMetrics {
        frames,
        duration_secs,
        avg_fps,
        avg_frame_ms,
        low_1_fps,
        low_01_fps,
        p95_ms,
        p95_fps,
        p99_ms,
        p99_fps,
        hitch_count,
        vram_peak_mb,
        timeline: Vec::new(),
    })
}

fn parse_intervals_line(line: &str) -> Option<IntervalsWindow> {
    let (_, rest) = line.split_once("times between presents over ")?;
    let (frames_str, rest) = rest.split_once(" frames:")?;
    let frames = frames_str.trim().parse::<u64>().ok()?;
    let (frame_part, _) = rest.split_once("; change from one to the next:").unwrap_or((rest, ""));
    let p95_ms = frame_part
        .split_once("95th percentile ")
        .and_then(|(_, after)| after.split(',').next())
        .and_then(|s| parse_opt_f64(s.trim()));
    let p99_ms = frame_part
        .split_once("99th ")
        .and_then(|(_, after)| after.split(',').next())
        .and_then(|s| parse_opt_f64(s.trim()));
    let total_us = rest
        .split_once("total interval ")
        .and_then(|(_, after)| after.split_whitespace().next())
        .and_then(|s| s.parse::<u64>().ok())?;
    Some(IntervalsWindow {
        frames,
        p95_ms,
        p99_ms,
        total_us,
    })
}

fn resolve_title_file(data_dir: &Path, fallback_base: &Path, file_name: &str) -> PathBuf {
    let root = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        data_dir.to_path_buf()
    };
    root.join(TITLE).join(file_name)
}

pub fn resolve_history_path(data_dir: &Path, fallback_base: &Path) -> PathBuf {
    resolve_title_file(data_dir, fallback_base, "session-history.json")
}

pub fn resolve_latest_path(data_dir: &Path, fallback_base: &Path) -> PathBuf {
    resolve_title_file(data_dir, fallback_base, "session-latest.json")
}

pub fn load(path: &Path) -> Result<Vec<SessionRecord>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("Reading {}", path.display())),
    };
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    if json.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(Vec::new());
    }
    serde_json::from_slice::<Vec<SessionRecord>>(json)
        .with_context(|| format!("Parsing session history from {}", path.display()))
}

pub fn load_for(data_dir: &Path, fallback_base: &Path) -> Result<Vec<SessionRecord>> {
    load(&resolve_history_path(data_dir, fallback_base))
}

pub fn save(path: &Path, records: &[SessionRecord]) -> Result<()> {
    let capped = if records.len() > MAX_RECORDS {
        &records[..MAX_RECORDS]
    } else {
        records
    };
    let mut bytes = serde_json::to_vec_pretty(capped)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
}

pub fn clear_for(data_dir: &Path, fallback_base: &Path) -> Result<()> {
    let path = resolve_history_path(data_dir, fallback_base);
    save(&path, &[])
}

fn sanitize_timeline(raw: Vec<SessionSample>) -> Vec<SessionSample> {
    let mut cleaned: Vec<SessionSample> = raw
        .into_iter()
        .filter_map(|sample| {
            let fps_valid = sample.fps.is_finite() && sample.fps > 0.0;
            let ms_valid = sample.frame_ms.is_finite() && sample.frame_ms > 0.0;
            if !fps_valid && !ms_valid {
                return None;
            }
            let fps = if fps_valid {
                sample.fps
            } else {
                1000.0 / sample.frame_ms
            };
            let frame_ms = if ms_valid {
                sample.frame_ms
            } else {
                1000.0 / sample.fps
            };
            Some(SessionSample {
                t_sec: sample.t_sec,
                fps,
                frame_ms,
                vram_mb: sample.vram_mb,
            })
        })
        .collect();

    if cleaned.len() > MAX_TIMELINE_SAMPLES {
        let len = cleaned.len();
        let mut downsampled = Vec::with_capacity(MAX_TIMELINE_SAMPLES);
        for i in 0..MAX_TIMELINE_SAMPLES {
            let idx = i * (len - 1) / (MAX_TIMELINE_SAMPLES - 1);
            downsampled.push(cleaned[idx].clone());
        }
        cleaned = downsampled;
    }
    cleaned
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

fn fmt_opt_f64(val: Option<f64>) -> String {
    val.filter(|v| v.is_finite())
        .map_or_else(String::new, |v| format!("{v:.2}"))
}

fn fmt_opt_u64(val: Option<u64>) -> String {
    val.map_or_else(String::new, |v| v.to_string())
}

fn validate_export_destination(destination: &Path, expected_ext: &str) -> Result<()> {
    config::absolute(destination)?;
    ensure!(
        destination
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(expected_ext)),
        "Export destination must be a .{expected_ext} file"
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
                "Export destination {} is a directory",
                destination.display()
            );
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err).with_context(|| format!("Checking {}", destination.display())),
    }
    Ok(())
}

fn serialize_csv(records: &[SessionRecord]) -> String {
    let mut out = String::from(
        "id,pid,startedAt,endedAt,durationSecs,frames,avgFps,avgFrameMs,low1Fps,low01Fps,p95Ms,p95Fps,p99Ms,p99Fps,hitchCount,vramPeakMb,console,resolution,ultrawide,upscaler,upscalerMode,frameGeneration,displaySync,textureDetail,profileName,timelineSamples\n",
    );
    for rec in records {
        let fields = [
            rec.id.clone(),
            rec.pid.to_string(),
            rec.started_at.to_string(),
            rec.ended_at.to_string(),
            rec.duration_secs.to_string(),
            rec.frames.to_string(),
            format!("{:.2}", finite_or_zero(rec.avg_fps)),
            fmt_opt_f64(rec.avg_frame_ms),
            fmt_opt_f64(rec.low_1_fps),
            fmt_opt_f64(rec.low_01_fps),
            fmt_opt_f64(rec.p95_ms),
            fmt_opt_f64(rec.p95_fps),
            fmt_opt_f64(rec.p99_ms),
            fmt_opt_f64(rec.p99_fps),
            rec.hitch_count.to_string(),
            fmt_opt_u64(rec.vram_peak_mb),
            rec.settings.console.clone(),
            rec.settings.resolution.clone(),
            rec.settings.ultrawide.to_string(),
            rec.settings.upscaler.clone(),
            rec.settings.upscaler_mode.clone(),
            rec.settings.frame_generation.clone(),
            rec.settings.display_sync.clone(),
            rec.settings.texture_detail.clone(),
            rec.settings.profile_name.clone().unwrap_or_default(),
            rec.timeline.len().to_string(),
        ];
        let escaped: Vec<String> = fields.iter().map(|f| csv_escape(f)).collect();
        out.push_str(&escaped.join(","));
        out.push('\n');
    }
    out
}

fn export_records(records: &[SessionRecord], format: &str, destination: &Path) -> Result<usize> {
    let fmt = format.trim().to_ascii_lowercase();
    let bytes = match fmt.as_str() {
        "csv" => {
            validate_export_destination(destination, "csv")?;
            serialize_csv(records).into_bytes()
        }
        "json" => {
            validate_export_destination(destination, "json")?;
            let mut buf = serde_json::to_vec_pretty(records)?;
            buf.push(b'\n');
            buf
        }
        _ => bail!("Unsupported export format '{format}'. Expected 'csv' or 'json'."),
    };
    atomic_write(destination, &bytes)?;
    Ok(records.len())
}

/// Exports session performance history located under `base` (either a `data_dir`,
/// a launcher base directory containing `data/7952987A/session-history.json`, or
/// a title directory directly) to CSV or JSON. Returns the exported record count.
pub fn export_history(base: &Path, format: &str, destination: &Path) -> Result<usize> {
    let candidates = [
        base.join(TITLE).join("session-history.json"),
        base.join("data").join(TITLE).join("session-history.json"),
        base.join("session-history.json"),
    ];
    let records = match candidates.iter().find(|p| p.is_file()) {
        Some(path) => load(path)?,
        None => Vec::new(),
    };
    export_records(&records, format, destination)
}

/// Exports session performance history resolved from `(data_dir, fallback_base)`
/// to CSV or JSON. Returns the exported record count.
pub fn export_history_for(
    data_dir: &Path,
    fallback_base: &Path,
    format: &str,
    destination: &Path,
) -> Result<usize> {
    let root = if data_dir.as_os_str().is_empty() {
        fallback_base.join("data")
    } else {
        data_dir.to_path_buf()
    };
    export_history(&root, format, destination)
}

fn read_matching_latest(
    path: &Path,
    pid: u32,
    started: u64,
    elapsed_secs: u64,
) -> Option<SessionLatest> {
    let bytes = fs::read(path).ok()?;
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let latest: SessionLatest = serde_json::from_slice(json).ok()?;
    let min_start = started.saturating_sub(5);
    let max_start = started.saturating_add(elapsed_secs).saturating_add(5);
    (latest.pid == pid && latest.started_at >= min_start && latest.started_at <= max_start)
        .then_some(latest)
}

fn snapshot_settings(config: &Config, fallback_base: &Path) -> SessionSettingsSnapshot {
    let ini = settings::load(&config.paths.data_dir).unwrap_or_default();
    let get = |key: &str| ini.get(key).cloned().unwrap_or_else(|| DEFAULT.to_owned());
    SessionSettingsSnapshot {
        console: config.launch.console.clone(),
        resolution: config.launch.resolution.clone(),
        ultrawide: config.launch.ultrawide,
        upscaler: get("upscaler"),
        upscaler_mode: get("upscaler_mode"),
        frame_generation: get("frame_generation"),
        display_sync: get("display_sync"),
        texture_detail: get("texture_detail"),
        profile_name: graphics_profiles::resolve_profile_name(
            &config.paths.data_dir,
            fallback_base,
            config.launch.active_graphics_profile.as_deref(),
        ),
    }
}

pub fn record_session_for(
    config: &Config,
    fallback_base: &Path,
    pid: u32,
    started_at: u64,
    ended_at: u64,
    elapsed_secs: u64,
    stdout_metrics: Option<ParsedPerfMetrics>,
) -> Result<Option<Vec<SessionRecord>>> {
    let latest_path = resolve_latest_path(&config.paths.data_dir, fallback_base);
    let latest = read_matching_latest(&latest_path, pid, started_at, elapsed_secs);

    let metrics = if let Some(latest) = latest {
        let avg_fps = finite_or_zero(latest.avg_fps);
        let avg_frame_ms = finite_pos(latest.avg_frame_ms)
            .or_else(|| (avg_fps > 0.0).then(|| 1000.0 / avg_fps));
        let p95_ms = finite_pos(latest.p95_ms);
        let p95_fps = finite_pos(latest.p95_fps).or_else(|| p95_ms.map(|ms| 1000.0 / ms));
        let p99_ms = finite_pos(latest.p99_ms);
        let p99_fps = finite_pos(latest.p99_fps).or_else(|| p99_ms.map(|ms| 1000.0 / ms));
        let duration_secs = latest
            .duration_secs
            .or_else(|| latest.total_us.map(|us| us / 1_000_000));
        let vram_peak_mb = latest
            .vram_peak_mb
            .or_else(|| latest.vram_peak_bytes.map(|b| b >> 20));
        ParsedPerfMetrics {
            frames: latest.frames,
            duration_secs,
            avg_fps,
            avg_frame_ms,
            low_1_fps: finite_pos(latest.low_1_fps),
            low_01_fps: finite_pos(latest.low_01_fps),
            p95_ms,
            p95_fps,
            p99_ms,
            p99_fps,
            hitch_count: latest.hitch_count,
            vram_peak_mb,
            timeline: sanitize_timeline(latest.timeline),
        }
    } else {
        stdout_metrics.unwrap_or_default()
    };

    if elapsed_secs < MIN_SESSION_SECS && metrics.frames == 0 {
        return Ok(None);
    }

    let duration_secs = if elapsed_secs > 0 {
        elapsed_secs
    } else {
        metrics.duration_secs.unwrap_or(0)
    };

    let record = SessionRecord {
        id: format!("{ended_at}-{pid}"),
        pid,
        started_at,
        ended_at,
        duration_secs,
        frames: metrics.frames,
        avg_fps: finite_or_zero(metrics.avg_fps),
        avg_frame_ms: finite_pos(metrics.avg_frame_ms),
        low_1_fps: finite_pos(metrics.low_1_fps),
        low_01_fps: finite_pos(metrics.low_01_fps),
        p95_ms: finite_pos(metrics.p95_ms),
        p95_fps: finite_pos(metrics.p95_fps),
        p99_ms: finite_pos(metrics.p99_ms),
        p99_fps: finite_pos(metrics.p99_fps),
        hitch_count: metrics.hitch_count,
        vram_peak_mb: metrics.vram_peak_mb,
        settings: snapshot_settings(config, fallback_base),
        timeline: sanitize_timeline(metrics.timeline),
    };

    let history_path = resolve_history_path(&config.paths.data_dir, fallback_base);
    let mut history = load(&history_path).unwrap_or_default();
    history.insert(0, record);
    history.truncate(MAX_RECORDS);
    save(&history_path, &history)?;
    Ok(Some(history))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Values;

    #[test]
    fn loads_older_or_partial_session_history_entries_gracefully() {
        let temp = tempfile::tempdir().unwrap();
        let path = resolve_history_path(temp.path(), temp.path());
        let legacy_json = r#"[
            {
                "id": "1765500000-1234",
                "avgFps": 58.4,
                "hitchCount": 2,
                "settings": { "console": "series-s" }
            }
        ]"#;
        atomic_write(&path, legacy_json.as_bytes()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "1765500000-1234");
        assert_eq!(loaded[0].avg_fps, 58.4);
        assert_eq!(loaded[0].hitch_count, 2);
        assert_eq!(loaded[0].low_1_fps, None);
        assert_eq!(loaded[0].settings.console, "series-s");
        assert_eq!(loaded[0].settings.upscaler, "");
    }

    #[test]
    fn parses_session_perf_and_intervals_stdout_fallbacks() {
        let line = "2026-12-13T22:00:00Z INFO session_perf   pid=4242 frames=3600 duration_secs=60 avg_fps=60.0 low1_fps=48.5 low01_fps=39.2 p95_ms=19.8 p99_ms=24.5 hitches=3 vram_peak_mb=6144";
        let mut collector = StdoutPerfCollector::default();
        collector.observe_line(line, 4242);
        let parsed = collector.into_metrics().unwrap();
        assert_eq!(parsed.frames, 3600);
        assert_eq!(parsed.duration_secs, Some(60));
        assert_eq!(parsed.avg_fps, 60.0);
        assert_eq!(parsed.low_1_fps, Some(48.5));
        assert_eq!(parsed.low_01_fps, Some(39.2));
        assert_eq!(parsed.p95_ms, Some(19.8));
        assert_eq!(parsed.p99_ms, Some(24.5));
        assert_eq!(parsed.hitch_count, 3);
        assert_eq!(parsed.vram_peak_mb, Some(6144));

        // Fallback to times between presents + hitch lines.
        let mut fallback = StdoutPerfCollector::default();
        fallback.observe_line(
            "times between presents over 120 frames: shortest 12.0 ms, median 16.0, 95th percentile 20.0, 99th 25.0, longest 40.0; change from one to the next: median 1.0 ms, 95th percentile 4.0, largest 10.0; total interval 2000000 us",
            9999,
        );
        fallback.observe_line("WARN larp_gpu::host: hitch: frame interval exceeded threshold", 9999);
        fallback.observe_line("WARN larp_gpu::host: hitch: frame interval exceeded threshold", 9999);
        let fb = fallback.into_metrics().unwrap();
        assert_eq!(fb.frames, 120);
        assert!((fb.avg_fps - 60.0).abs() < 0.01);
        assert_eq!(fb.p95_ms, Some(20.0));
        assert_eq!(fb.p99_ms, Some(25.0));
        assert_eq!(fb.hitch_count, 2);
    }

    #[test]
    fn records_from_session_latest_snapshots_settings_and_caps_at_100() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("launcher");
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let mut config = Config::default();
        config.paths.data_dir = data_dir.clone();
        config.launch.console = "series-s".into();
        config.launch.resolution = "3440x1440".into();
        config.launch.ultrawide = true;
        config.launch.active_graphics_profile = Some("8gb-smooth".into());

        settings::save(
            &data_dir,
            &Values::from([
                ("upscaler".into(), "dlss".into()),
                ("upscaler_mode".into(), "balanced".into()),
                ("display_sync".into(), "vrr".into()),
                ("texture_detail".into(), "1 level down".into()),
            ]),
        )
        .unwrap();

        let latest_path = resolve_latest_path(&data_dir, &base);
        let latest_json = serde_json::json!({
            "pid": 5555,
            "startedAt": 1_765_500_002u64,
            "frames": 7200,
            "avgFps": 82.5,
            "avgFrameMs": 12.12,
            "low1Fps": 61.3,
            "low01Fps": 52.0,
            "p95Ms": 16.0,
            "p95Fps": 62.5,
            "p99Ms": 19.5,
            "p99Fps": 51.28,
            "hitchCount": 1,
            "vramPeakMb": 5920
        });
        atomic_write(&latest_path, latest_json.to_string().as_bytes()).unwrap();

        let history = record_session_for(
            &config,
            &base,
            5555,
            1_765_500_000,
            1_765_500_090,
            90,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].pid, 5555);
        assert_eq!(history[0].frames, 7200);
        assert_eq!(history[0].vram_peak_mb, Some(5920));
        assert_eq!(history[0].settings.upscaler, "dlss");
        assert_eq!(history[0].settings.upscaler_mode, "balanced");
        assert_eq!(history[0].settings.profile_name.as_deref(), Some("8 GB Smooth"));

        // Mismatched PID in session-latest.json must not be used; short <3s with 0 frames ignored.
        let ignored = record_session_for(&config, &base, 9999, 1_765_500_200, 1_765_500_201, 1, None).unwrap();
        assert!(ignored.is_none());

        // Cap at 100 entries, newest first.
        for i in 0..105u64 {
            let _ = record_session_for(
                &config,
                &base,
                7000 + i as u32,
                1_765_501_000 + i * 10,
                1_765_501_005 + i * 10,
                5,
                Some(ParsedPerfMetrics {
                    frames: 300,
                    avg_fps: 60.0 + i as f64,
                    ..Default::default()
                }),
            )
            .unwrap()
            .unwrap();
        }
        let final_list = load_for(&data_dir, &base).unwrap();
        assert_eq!(final_list.len(), MAX_RECORDS);
        assert_eq!(final_list[0].pid, 7104);
        assert_eq!(final_list[99].pid, 7005);

        clear_for(&data_dir, &base).unwrap();
        assert!(load_for(&data_dir, &base).unwrap().is_empty());
    }

    #[test]
    fn ingests_and_bounds_session_timeline_and_exports_csv_and_json() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().join("launcher");
        let data_dir = temp.path().join("data");
        fs::create_dir_all(&base).unwrap();
        fs::create_dir_all(&data_dir).unwrap();

        let mut config = Config::default();
        config.paths.data_dir = data_dir.clone();
        config.launch.console = "series-x".into();
        config.launch.resolution = "3440x1440".into();

        // Build 150 timeline points (exceeding 120 cap) to verify downsampling preserves endpoints.
        let mut timeline = Vec::new();
        for i in 0..150u64 {
            timeline.push(serde_json::json!({
                "tSec": i * 5,
                "fps": 55.0 + (i as f64) * 0.1,
                "frameMs": 1000.0 / (55.0 + (i as f64) * 0.1),
                "vramMb": 6000 + i * 2
            }));
        }
        let latest_path = resolve_latest_path(&data_dir, &base);
        let latest_json = serde_json::json!({
            "pid": 8888,
            "startedAt": 1_765_600_001u64,
            "frames": 10_000,
            "avgFps": 62.5,
            "avgFrameMs": 16.0,
            "hitchCount": 2,
            "vramPeakMb": 6298,
            "timeline": timeline
        });
        atomic_write(&latest_path, latest_json.to_string().as_bytes()).unwrap();

        let mut history = record_session_for(
            &config,
            &base,
            8888,
            1_765_600_000,
            1_765_600_750,
            750,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].timeline.len(), MAX_TIMELINE_SAMPLES);
        assert_eq!(history[0].timeline.first().unwrap().t_sec, 0);
        assert_eq!(history[0].timeline.last().unwrap().t_sec, 149 * 5);

        // Give the profile a comma & quotes to verify strict RFC-4180 CSV escaping.
        history[0].settings.profile_name = Some("Ultra \"RTX\", 4K".into());
        save(&resolve_history_path(&data_dir, &base), &history).unwrap();

        let csv_path = temp.path().join("sessions.csv");
        let csv_count = export_history(&data_dir, "csv", &csv_path).unwrap();
        assert_eq!(csv_count, 1);
        let csv_text = fs::read_to_string(&csv_path).unwrap();
        assert!(csv_text.starts_with("id,pid,startedAt,"));
        assert!(csv_text.contains("\"Ultra \"\"RTX\"\", 4K\""));
        assert!(csv_text.contains(",120\n"));

        let json_path = temp.path().join("sessions.json");
        let json_count = export_history_for(&data_dir, &base, "json", &json_path).unwrap();
        assert_eq!(json_count, 1);
        let round_tripped: Vec<SessionRecord> =
            serde_json::from_slice(&fs::read(&json_path).unwrap()).unwrap();
        assert_eq!(round_tripped.len(), 1);
        assert_eq!(round_tripped[0].timeline.len(), MAX_TIMELINE_SAMPLES);

        // Reject unsupported format or mismatched extension.
        assert!(export_history(&data_dir, "xml", &temp.path().join("bad.xml")).is_err());
        assert!(export_history(&data_dir, "csv", &temp.path().join("wrong.json")).is_err());
    }
}
