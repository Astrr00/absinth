//! Session-wide frame-time, hitch, and VRAM peak telemetry.
//!
//! Records every presented frame after the first present inside `Meter::frame()`
//! regardless of whether the F9 performance overlay is open, samples dedicated
//! VRAM once per second, persists periodic ~10 s snapshots on a low-priority
//! background writer thread without blocking `Present`, and flushes atomically
//! on suspend or exit to `<data_dir>\7952987A\session-latest.json`.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 100 µs (0.1 ms) histogram resolution covering `[0, 1000.0 ms)`.
const BUCKET_US: u32 = 100;
const BUCKETS: usize = 10_000;
const OVERFLOW_US: u32 = BUCKETS as u32 * BUCKET_US;
const PERIODIC_FLUSH_MS: u64 = 10_000;

/// Maximum timeline points retained in memory and persisted to `session-latest.json`
/// (`120 * 32 B = 3,840 B < 4 KB`).
pub const MAX_TIMELINE_POINTS: usize = 120;
/// Base timeline sampling cadence (~5 seconds) before automatic 2x downsampling.
pub const TIMELINE_BASE_INTERVAL_SECS: u64 = 5;

/// One sampled (or downsampled) session timeline point serialized into `session-latest.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineSample {
    pub t_sec: u64,
    pub fps: f64,
    pub frame_ms: f64,
    pub vram_mb: Option<u32>,
}

/// Accumulates exact frame totals, a fixed 40 KB frame-time histogram,
/// and a bounded `<= 120`-point session timeline (< 4 KB).
#[derive(Clone, Debug)]
pub struct SessionTracker {
    buckets: Vec<u32>,
    overflow_us: Vec<u32>,
    frames: u64,
    total_us: u128,
    hitch_count: u64,
    vram_peak_bytes: u64,
    vram_sampled: bool,
    latest_vram_bytes: Option<u64>,
    timeline: Vec<TimelineSample>,
    timeline_interval_secs: u64,
    next_sample_sec: u64,
    window_frames: u64,
    window_us: u128,
    started_at: u64,
    pid: u32,
}

/// Computed summary metrics for a session snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionMetrics {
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
    pub timeline: Vec<TimelineSample>,
}

fn merge_timeline_slice(slice: &[TimelineSample]) -> TimelineSample {
    let last = slice.last().expect("non-empty timeline bucket");
    let mut sum_ms = 0.0f64;
    let mut count = 0usize;
    let mut max_vram: Option<u32> = None;
    for s in slice {
        if s.frame_ms.is_finite() && s.frame_ms > 0.0 {
            sum_ms += s.frame_ms;
            count += 1;
        }
        if let Some(v) = s.vram_mb {
            max_vram = Some(max_vram.map_or(v, |prev| prev.max(v)));
        }
    }
    let frame_ms = if count > 0 { sum_ms / (count as f64) } else { 0.0 };
    let fps = if frame_ms > 0.0 && frame_ms.is_finite() {
        1000.0 / frame_ms
    } else {
        0.0
    };
    TimelineSample {
        t_sec: last.t_sec,
        fps: if fps.is_finite() { fps } else { 0.0 },
        frame_ms: if frame_ms.is_finite() { frame_ms } else { 0.0 },
        vram_mb: max_vram,
    }
}

/// Cleanly downsamples `samples` to at most `max_points` contiguous time buckets,
/// preserving monotonic timestamps, mean frame time, harmonic FPS, and peak VRAM per bucket.
pub fn downsample_timeline(samples: &[TimelineSample], max_points: usize) -> Vec<TimelineSample> {
    if max_points == 0 || samples.is_empty() {
        return Vec::new();
    }
    if samples.len() <= max_points {
        return samples.to_vec();
    }
    let n = samples.len();
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let start = i * n / max_points;
        let end = ((i + 1) * n / max_points).max(start + 1).min(n);
        out.push(merge_timeline_slice(&samples[start..end]));
    }
    out
}

impl SessionTracker {
    pub fn new(started_at: u64, pid: u32) -> Self {
        Self {
            buckets: vec![0; BUCKETS],
            overflow_us: Vec::new(),
            frames: 0,
            total_us: 0,
            hitch_count: 0,
            vram_peak_bytes: 0,
            vram_sampled: false,
            latest_vram_bytes: None,
            timeline: Vec::new(),
            timeline_interval_secs: TIMELINE_BASE_INTERVAL_SECS,
            next_sample_sec: TIMELINE_BASE_INTERVAL_SECS,
            window_frames: 0,
            window_us: 0,
            started_at,
            pid,
        }
    }

    pub fn record_frame(&mut self, dt_us: u32, is_hitch: bool) {
        let elapsed_secs = (self.total_us.saturating_add(u128::from(dt_us)) / 1_000_000)
            .min(u128::from(u64::MAX)) as u64;
        self.record_frame_at(dt_us, is_hitch, elapsed_secs);
    }

    /// Records one presented frame at `elapsed_secs` since session start,
    /// sampling the bounded session timeline roughly every 5 s (or 2^k * 5 s after compaction).
    pub fn record_frame_at(&mut self, dt_us: u32, is_hitch: bool, elapsed_secs: u64) {
        self.frames = self.frames.saturating_add(1);
        self.total_us = self.total_us.saturating_add(u128::from(dt_us));
        if is_hitch {
            self.hitch_count = self.hitch_count.saturating_add(1);
        }
        if dt_us < OVERFLOW_US {
            let idx = (dt_us / BUCKET_US) as usize;
            self.buckets[idx] = self.buckets[idx].saturating_add(1);
        } else {
            self.overflow_us.push(dt_us);
        }

        self.window_frames = self.window_frames.saturating_add(1);
        self.window_us = self.window_us.saturating_add(u128::from(dt_us));
        if elapsed_secs >= self.next_sample_sec {
            if self.timeline.len() >= MAX_TIMELINE_POINTS {
                let old_interval = self.timeline_interval_secs;
                self.compact_timeline_in_place();
                self.next_sample_sec = self.next_sample_sec.saturating_add(old_interval);
            }
            if elapsed_secs >= self.next_sample_sec {
                if let Some(sample) = self.build_window_sample(elapsed_secs) {
                    self.timeline.push(sample);
                }
                self.window_frames = 0;
                self.window_us = 0;
                self.next_sample_sec = elapsed_secs.saturating_add(self.timeline_interval_secs);
            }
        }
    }

    fn build_window_sample(&self, t_sec: u64) -> Option<TimelineSample> {
        if self.window_frames == 0 || self.window_us == 0 {
            return None;
        }
        let frame_ms = (self.window_us as f64) / (self.window_frames as f64) / 1000.0;
        let fps = (self.window_frames as f64) * 1_000_000.0 / (self.window_us as f64);
        if !frame_ms.is_finite() || frame_ms <= 0.0 || !fps.is_finite() {
            return None;
        }
        let vram_mb = self
            .latest_vram_bytes
            .map(|b| u32::try_from(b >> 20).unwrap_or(u32::MAX));
        Some(TimelineSample { t_sec, fps, frame_ms, vram_mb })
    }

    fn compact_timeline_in_place(&mut self) {
        let mut compacted = Vec::with_capacity(self.timeline.len().div_ceil(2));
        for pair in self.timeline.chunks(2) {
            compacted.push(merge_timeline_slice(pair));
        }
        self.timeline = compacted;
        self.timeline_interval_secs = self.timeline_interval_secs.saturating_mul(2);
    }

    pub fn record_vram_bytes(&mut self, bytes: u64) {
        self.vram_sampled = true;
        self.vram_peak_bytes = self.vram_peak_bytes.max(bytes);
        self.latest_vram_bytes = Some(bytes);
    }

    #[inline]
    fn bucket_ms(index: usize) -> f64 {
        (index as f64 + 0.5) * (f64::from(BUCKET_US) / 1000.0)
    }

    fn mean_slowest_ms(&self, count: u64) -> Option<f64> {
        if count == 0 || self.frames == 0 {
            return None;
        }
        let k = count.min(self.frames);
        let mut remaining = k;
        let mut sum_ms = 0.0f64;

        if !self.overflow_us.is_empty() {
            let mut overflow = self.overflow_us.clone();
            overflow.sort_unstable_by(|a, b| b.cmp(a));
            for us in overflow.into_iter().take(remaining as usize) {
                sum_ms += f64::from(us) / 1000.0;
                remaining -= 1;
            }
        }

        if remaining > 0 {
            for (idx, &bucket_count) in self.buckets.iter().enumerate().rev() {
                if bucket_count == 0 {
                    continue;
                }
                let take = u64::from(bucket_count).min(remaining);
                sum_ms += (take as f64) * Self::bucket_ms(idx);
                remaining -= take;
                if remaining == 0 {
                    break;
                }
            }
        }

        let mean = sum_ms / (k as f64);
        (mean > 0.0 && mean.is_finite()).then_some(mean)
    }

    fn percentile_ms(&self, share: f64) -> Option<f64> {
        if self.frames < 2 {
            return None;
        }
        let target = (((self.frames - 1) as f64 * share).round() as u64).min(self.frames - 1);
        let mut cum = 0u64;
        for (idx, &bucket_count) in self.buckets.iter().enumerate() {
            if bucket_count == 0 {
                continue;
            }
            cum += u64::from(bucket_count);
            if target < cum {
                return Some(Self::bucket_ms(idx));
            }
        }
        if !self.overflow_us.is_empty() {
            let mut overflow = self.overflow_us.clone();
            overflow.sort_unstable();
            let offset = (target - cum) as usize;
            if let Some(&us) = overflow.get(offset) {
                return Some(f64::from(us) / 1000.0);
            }
        }
        None
    }

    pub fn metrics(&self, duration_secs: u64, ended_at: u64) -> SessionMetrics {
        let vram_peak_mb = self.vram_sampled.then_some(self.vram_peak_bytes >> 20);
        if self.frames == 0 || self.total_us == 0 {
            return SessionMetrics {
                pid: self.pid,
                started_at: self.started_at,
                ended_at,
                duration_secs,
                frames: self.frames,
                avg_fps: 0.0,
                avg_frame_ms: None,
                low_1_fps: None,
                low_01_fps: None,
                p95_ms: None,
                p95_fps: None,
                p99_ms: None,
                p99_fps: None,
                hitch_count: self.hitch_count,
                vram_peak_mb,
                timeline: Vec::new(),
            };
        }

        let avg_frame_ms_val = (self.total_us as f64) / (self.frames as f64) / 1000.0;
        let avg_fps_val = (self.frames as f64) * 1_000_000.0 / (self.total_us as f64);
        let avg_frame_ms = avg_frame_ms_val.is_finite().then_some(avg_frame_ms_val);
        let avg_fps = if avg_fps_val.is_finite() { avg_fps_val } else { 0.0 };

        let fps_from_ms = |ms: f64| -> Option<f64> {
            if ms > 0.0 && ms.is_finite() {
                let fps = 1000.0 / ms;
                fps.is_finite().then_some(fps)
            } else {
                None
            }
        };

        let (low_1_fps, low_01_fps) = if self.frames >= 100 {
            let one = self.frames.div_ceil(100);
            let tenth = self.frames.div_ceil(1000);
            (
                self.mean_slowest_ms(one).and_then(fps_from_ms),
                self.mean_slowest_ms(tenth).and_then(fps_from_ms),
            )
        } else {
            (None, None)
        };

        let (p95_ms, p95_fps, p99_ms, p99_fps) = if self.frames >= 2 {
            let p95 = self.percentile_ms(0.95).filter(|v| v.is_finite());
            let p99 = self.percentile_ms(0.99).filter(|v| v.is_finite());
            (p95, p95.and_then(fps_from_ms), p99, p99.and_then(fps_from_ms))
        } else {
            (None, None, None, None)
        };

        let mut timeline = self.timeline.clone();
        if let Some(tail_t) = match timeline.last() {
            Some(last) => Some(duration_secs.max(last.t_sec.saturating_add(1))),
            None => Some(duration_secs),
        } && let Some(tail) = self.build_window_sample(tail_t)
        {
            timeline.push(tail);
            if timeline.len() > MAX_TIMELINE_POINTS {
                timeline = downsample_timeline(&timeline, MAX_TIMELINE_POINTS);
            }
        }

        SessionMetrics {
            pid: self.pid,
            started_at: self.started_at,
            ended_at,
            duration_secs,
            frames: self.frames,
            avg_fps,
            avg_frame_ms,
            low_1_fps,
            low_01_fps,
            p95_ms,
            p95_fps,
            p99_ms,
            p99_fps,
            hitch_count: self.hitch_count,
            vram_peak_mb,
            timeline,
        }
    }
}

impl SessionMetrics {
    /// Formats `session-latest.json` manually (zero `serde`/`serde_json` dependency).
    pub fn to_json(&self) -> String {
        fn push_opt_f64(out: &mut String, val: Option<f64>) {
            match val {
                Some(v) if v.is_finite() => {
                    let _ = write!(out, "{v:.3}");
                }
                _ => out.push_str("null"),
            }
        }
        fn push_f64(out: &mut String, val: f64) {
            if val.is_finite() {
                let _ = write!(out, "{val:.3}");
            } else {
                out.push_str("0.000");
            }
        }
        fn push_f64_1(out: &mut String, val: f64) {
            if val.is_finite() {
                let _ = write!(out, "{val:.1}");
            } else {
                out.push_str("0.0");
            }
        }
        fn push_opt_u64(out: &mut String, val: Option<u64>) {
            match val {
                Some(v) => {
                    let _ = write!(out, "{v}");
                }
                None => out.push_str("null"),
            }
        }

        let mut out = String::with_capacity(384 + self.timeline.len() * 64);
        let _ = writeln!(out, "{{");
        let _ = writeln!(out, "  \"version\": 1,");
        let _ = writeln!(out, "  \"pid\": {},", self.pid);
        let _ = writeln!(out, "  \"startedAt\": {},", self.started_at);
        let _ = writeln!(out, "  \"endedAt\": {},", self.ended_at);
        let _ = writeln!(out, "  \"durationSecs\": {},", self.duration_secs);
        let _ = writeln!(out, "  \"frames\": {},", self.frames);
        out.push_str("  \"avgFps\": ");
        push_f64(&mut out, self.avg_fps);
        out.push_str(",\n  \"avgFrameMs\": ");
        push_opt_f64(&mut out, self.avg_frame_ms);
        out.push_str(",\n  \"low1Fps\": ");
        push_opt_f64(&mut out, self.low_1_fps);
        out.push_str(",\n  \"low01Fps\": ");
        push_opt_f64(&mut out, self.low_01_fps);
        out.push_str(",\n  \"p95Ms\": ");
        push_opt_f64(&mut out, self.p95_ms);
        out.push_str(",\n  \"p95Fps\": ");
        push_opt_f64(&mut out, self.p95_fps);
        out.push_str(",\n  \"p99Ms\": ");
        push_opt_f64(&mut out, self.p99_ms);
        out.push_str(",\n  \"p99Fps\": ");
        push_opt_f64(&mut out, self.p99_fps);
        let _ = writeln!(out, ",");
        let _ = writeln!(out, "  \"hitchCount\": {},", self.hitch_count);
        out.push_str("  \"vramPeakMb\": ");
        push_opt_u64(&mut out, self.vram_peak_mb);
        out.push_str(",\n  \"timeline\": [");
        for (i, sample) in self.timeline.iter().enumerate() {
            if i == 0 {
                out.push('\n');
            } else {
                out.push_str(",\n");
            }
            out.push_str("    { \"tSec\": ");
            let _ = write!(out, "{}", sample.t_sec);
            out.push_str(", \"fps\": ");
            push_f64_1(&mut out, sample.fps);
            out.push_str(", \"frameMs\": ");
            push_f64_1(&mut out, sample.frame_ms);
            out.push_str(", \"vramMb\": ");
            push_opt_u64(&mut out, sample.vram_mb.map(u64::from));
            out.push_str(" }");
        }
        if !self.timeline.is_empty() {
            out.push_str("\n  ");
        }
        out.push_str("]\n}\n");
        out
    }

    pub fn format_stdout_line(&self) -> String {
        let fmt_opt = |v: Option<f64>| match v {
            Some(x) if x.is_finite() => format!("{x:.2}"),
            _ => String::from("none"),
        };
        let avg_fps = if self.avg_fps.is_finite() { self.avg_fps } else { 0.0 };
        format!(
            "session_perf   pid={} frames={} duration_secs={} avg_fps={:.2} low1_fps={} low01_fps={} p95_ms={} p99_ms={} hitches={} vram_peak_mb={}",
            self.pid,
            self.frames,
            self.duration_secs,
            avg_fps,
            fmt_opt(self.low_1_fps),
            fmt_opt(self.low_01_fps),
            fmt_opt(self.p95_ms),
            fmt_opt(self.p99_ms),
            self.hitch_count,
            self.vram_peak_mb.unwrap_or(0),
        )
    }
}

struct GlobalSession {
    path: PathBuf,
    started_instant: Instant,
    tracker: Mutex<SessionTracker>,
    last_periodic_ms: AtomicU64,
    emitted_stdout: AtomicBool,
    writer_state: Mutex<bool>,
    writer_cv: Condvar,
}

static GLOBAL: OnceLock<GlobalSession> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn write_json_atomic(path: &Path, json: &str) -> std::io::Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "session path has no parent")
    })?;
    fs::create_dir_all(parent)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(
        ".session-latest.{}.{}.tmp",
        std::process::id(),
        seq
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

fn snapshot_metrics(session: &GlobalSession) -> SessionMetrics {
    let tracker = session.tracker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let duration_secs = session.started_instant.elapsed().as_secs();
    let ended_at = unix_now();
    tracker.metrics(duration_secs, ended_at)
}

fn writer_loop(session: &'static GlobalSession) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }

    loop {
        {
            let guard = session.writer_state.lock().unwrap_or_else(|e| e.into_inner());
            let mut pending = session
                .writer_cv
                .wait_while(guard, |p| !*p)
                .unwrap_or_else(|e| e.into_inner());
            *pending = false;
        }
        let metrics = snapshot_metrics(session);
        let json = metrics.to_json();
        if let Err(error) = write_json_atomic(&session.path, &json) {
            tracing::warn!(%error, path = %session.path.display(), "session_perf: periodic write failed");
        }
    }
}

/// Initializes global session telemetry and starts the low-priority background writer.
/// Safe to call multiple times (only the first call initializes).
pub fn init(path: PathBuf) {
    if GLOBAL.get().is_some() {
        return;
    }
    let started_at = unix_now();
    let session = GlobalSession {
        path,
        started_instant: Instant::now(),
        tracker: Mutex::new(SessionTracker::new(started_at, std::process::id())),
        last_periodic_ms: AtomicU64::new(0),
        emitted_stdout: AtomicBool::new(false),
        writer_state: Mutex::new(false),
        writer_cv: Condvar::new(),
    };
    if GLOBAL.set(session).is_err() {
        return;
    }
    if let Some(global) = GLOBAL.get() {
        let _ = std::thread::Builder::new()
            .name("larp-session-perf".into())
            .spawn(move || writer_loop(global));
    }
}

/// Records one presented frame interval after the first present.
#[inline]
pub fn record_frame(dt_us: u32, is_hitch: bool) {
    let Some(session) = GLOBAL.get() else {
        return;
    };
    let elapsed_secs = session.started_instant.elapsed().as_secs();
    let mut tracker = session.tracker.lock().unwrap_or_else(|e| e.into_inner());
    tracker.record_frame_at(dt_us, is_hitch, elapsed_secs);
}

/// Records a dedicated VRAM sample (in bytes) to track peak usage.
#[inline]
pub fn record_vram_bytes(bytes: u64) {
    let Some(session) = GLOBAL.get() else {
        return;
    };
    let mut tracker = session.tracker.lock().unwrap_or_else(|e| e.into_inner());
    tracker.record_vram_bytes(bytes);
}

/// Schedules an asynchronous background write at most once every ~10 seconds.
/// Never performs file I/O or blocks `Present`.
pub fn maybe_flush_periodic() {
    let Some(session) = GLOBAL.get() else {
        return;
    };
    let elapsed_ms = session.started_instant.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    let last = session.last_periodic_ms.load(Ordering::Relaxed);
    if elapsed_ms.saturating_sub(last) < PERIODIC_FLUSH_MS {
        return;
    }
    if session
        .last_periodic_ms
        .compare_exchange(last, elapsed_ms, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    if let Ok(mut pending) = session.writer_state.try_lock() {
        *pending = true;
        session.writer_cv.notify_one();
    }
}

/// Synchronously writes `session-latest.json` atomically and emits the
/// structured `session_perf` stdout line once. Idempotent and safe to call
/// multiple times across suspend and exit paths.
pub fn flush() {
    let Some(session) = GLOBAL.get() else {
        return;
    };
    let metrics = snapshot_metrics(session);
    let json = metrics.to_json();
    if let Err(error) = write_json_atomic(&session.path, &json) {
        tracing::warn!(%error, path = %session.path.display(), "session_perf: failed to write session-latest.json");
    }
    if !session.emitted_stdout.swap(true, Ordering::AcqRel) {
        println!("{}", metrics.format_stdout_line());
    }
    // Keep periodic timer current so no immediate duplicate periodic write fires right after flush.
    let elapsed_ms = session.started_instant.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    session.last_periodic_ms.store(elapsed_ms, Ordering::Relaxed);
    let _ = Duration::from_secs(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_metrics(samples_us: &[u32], hitches: u64, vram_bytes: Option<u64>) -> SessionMetrics {
        let frames = samples_us.len() as u64;
        let total_us: u128 = samples_us.iter().map(|&u| u128::from(u)).sum();
        let vram_peak_mb = vram_bytes.map(|b| b >> 20);
        if frames == 0 || total_us == 0 {
            return SessionMetrics {
                pid: 42,
                started_at: 1000,
                ended_at: 1060,
                duration_secs: 60,
                frames,
                avg_fps: 0.0,
                avg_frame_ms: None,
                low_1_fps: None,
                low_01_fps: None,
                p95_ms: None,
                p95_fps: None,
                p99_ms: None,
                p99_fps: None,
                hitch_count: hitches,
                vram_peak_mb,
                timeline: Vec::new(),
            };
        }
        let mut sorted = samples_us.to_vec();
        sorted.sort_unstable();
        let avg_frame_ms = (total_us as f64) / (frames as f64) / 1000.0;
        let avg_fps = (frames as f64) * 1_000_000.0 / (total_us as f64);

        let mean_slowest = |k: usize| -> f64 {
            let sum: f64 = sorted.iter().rev().take(k).map(|&u| f64::from(u) / 1000.0).sum();
            sum / (k as f64)
        };
        let (low_1_fps, low_01_fps) = if frames >= 100 {
            let one = (frames as usize).div_ceil(100);
            let tenth = (frames as usize).div_ceil(1000);
            (Some(1000.0 / mean_slowest(one)), Some(1000.0 / mean_slowest(tenth)))
        } else {
            (None, None)
        };
        let pct = |share: f64| -> f64 {
            let idx = ((sorted.len() - 1) as f64 * share).round() as usize;
            f64::from(sorted[idx]) / 1000.0
        };
        let (p95_ms, p95_fps, p99_ms, p99_fps) = if frames >= 2 {
            let p95 = pct(0.95);
            let p99 = pct(0.99);
            (Some(p95), Some(1000.0 / p95), Some(p99), Some(1000.0 / p99))
        } else {
            (None, None, None, None)
        };
        SessionMetrics {
            pid: 42,
            started_at: 1000,
            ended_at: 1060,
            duration_secs: 60,
            frames,
            avg_fps,
            avg_frame_ms: Some(avg_frame_ms),
            low_1_fps,
            low_01_fps,
            p95_ms,
            p95_fps,
            p99_ms,
            p99_fps,
            hitch_count: hitches,
            vram_peak_mb,
            timeline: Vec::new(),
        }
    }

    #[test]
    fn histogram_metrics_match_sorted_vector_reference_including_overflow() {
        let mut tracker = SessionTracker::new(1000, 42);
        let mut samples = Vec::with_capacity(2500);
        let mut hitches = 0u64;
        for i in 0..2495u32 {
            let dt = 8_000 + ((i * 73) % 18_000);
            samples.push(dt);
            tracker.record_frame(dt, false);
        }
        // Add normal hitches and >= 1000ms overflow frames.
        for dt in [75_000u32, 95_000, 120_000, 1_150_000, 1_450_000] {
            samples.push(dt);
            tracker.record_frame(dt, true);
            hitches += 1;
        }
        tracker.record_vram_bytes(5_200 << 20);
        tracker.record_vram_bytes(6_450 << 20);
        tracker.record_vram_bytes(6_100 << 20);

        let got = tracker.metrics(60, 1060);
        let expected = reference_metrics(&samples, hitches, Some(6_450 << 20));

        assert_eq!(got.pid, 42);
        assert_eq!(got.frames, 2500);
        assert_eq!(got.hitch_count, 5);
        assert_eq!(got.vram_peak_mb, Some(6450));
        assert!((got.avg_fps - expected.avg_fps).abs() < 1e-9);
        assert!((got.avg_frame_ms.unwrap() - expected.avg_frame_ms.unwrap()).abs() < 1e-9);

        // 100 us bucket quantization => max 0.05 ms error on bucketed percentiles/means.
        assert!((got.p95_ms.unwrap() - expected.p95_ms.unwrap()).abs() <= 0.1);
        assert!((got.p99_ms.unwrap() - expected.p99_ms.unwrap()).abs() <= 0.1);
        assert!((got.low_1_fps.unwrap() - expected.low_1_fps.unwrap()).abs() < 0.25);
        assert!((got.low_01_fps.unwrap() - expected.low_01_fps.unwrap()).abs() < 0.05);
        assert!((got.p95_fps.unwrap() - 1000.0 / got.p95_ms.unwrap()).abs() < 1e-9);
        assert!((got.p99_fps.unwrap() - 1000.0 / got.p99_ms.unwrap()).abs() < 1e-9);
    }

    #[test]
    fn edge_cases_zero_one_and_fifty_frames_never_produce_nan_or_inf() {
        // 0 frames
        let t0 = SessionTracker::new(100, 7);
        let m0 = t0.metrics(0, 100);
        assert_eq!(m0.frames, 0);
        assert_eq!(m0.avg_fps, 0.0);
        assert_eq!(m0.avg_frame_ms, None);
        assert_eq!(m0.low_1_fps, None);
        assert_eq!(m0.low_01_fps, None);
        assert_eq!(m0.p95_ms, None);
        assert_eq!(m0.p99_ms, None);
        assert_eq!(m0.vram_peak_mb, None);
        let j0 = m0.to_json();
        assert!(!j0.contains("NaN") && !j0.contains("inf") && !j0.contains("Inf"));
        assert!(j0.contains("\"avgFps\": 0.000"));
        assert!(j0.contains("\"low1Fps\": null"));

        // 0 total_us with non-zero frames
        let mut tz = SessionTracker::new(100, 7);
        for _ in 0..150 {
            tz.record_frame(0, false);
        }
        let mz = tz.metrics(1, 101);
        assert_eq!(mz.avg_fps, 0.0);
        assert_eq!(mz.avg_frame_ms, None);
        assert_eq!(mz.low_1_fps, None);

        // 1 frame
        let mut t1 = SessionTracker::new(100, 7);
        t1.record_frame(16_667, false);
        let m1 = t1.metrics(1, 101);
        assert_eq!(m1.frames, 1);
        assert!(m1.avg_fps.is_finite() && (m1.avg_fps - 60.0).abs() < 0.01);
        assert_eq!(m1.p95_ms, None);
        assert_eq!(m1.p99_ms, None);
        assert_eq!(m1.low_1_fps, None);
        assert_eq!(m1.low_01_fps, None);

        // 50 frames (< 100 => percentiles present, lows None)
        let mut t50 = SessionTracker::new(100, 7);
        for i in 0..50u32 {
            t50.record_frame(10_000 + i * 200, false);
        }
        let m50 = t50.metrics(2, 102);
        assert_eq!(m50.frames, 50);
        assert!(m50.p95_ms.is_some() && m50.p95_fps.is_some());
        assert!(m50.p99_ms.is_some() && m50.p99_fps.is_some());
        assert_eq!(m50.low_1_fps, None);
        assert_eq!(m50.low_01_fps, None);
    }

    #[test]
    fn atomic_json_write_contains_all_expected_fields_and_leaves_no_temp_files() {
        let mut tracker = SessionTracker::new(1_700_000_000, 9876);
        for _ in 0..120 {
            tracker.record_frame(12_500, false);
        }
        tracker.record_frame(80_000, true);
        tracker.record_vram_bytes(4_096 << 20);
        let metrics = tracker.metrics(15, 1_700_000_015);
        let json = metrics.to_json();

        for expected_key in [
            "\"pid\": 9876",
            "\"startedAt\": 1700000000",
            "\"endedAt\": 1700000015",
            "\"durationSecs\": 15",
            "\"frames\": 121",
            "\"avgFps\": ",
            "\"avgFrameMs\": ",
            "\"low1Fps\": ",
            "\"low01Fps\": ",
            "\"p95Ms\": ",
            "\"p95Fps\": ",
            "\"p99Ms\": ",
            "\"p99Fps\": ",
            "\"hitchCount\": 1",
            "\"vramPeakMb\": 4096",
        ] {
            assert!(json.contains(expected_key), "missing {expected_key} in {json}");
        }

        let line = metrics.format_stdout_line();
        assert!(line.starts_with("session_perf   pid=9876 frames=121 duration_secs=15 "));
        assert!(line.contains("hitches=1 vram_peak_mb=4096"));

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-session-perf-test-{}-{nonce}", std::process::id()));
        let path = dir.join("7952987A").join("session-latest.json");
        write_json_atomic(&path, &json).unwrap();
        let read_back = fs::read_to_string(&path).unwrap();
        assert_eq!(read_back, json);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeline_sampling_downsamples_cleanly_under_memory_budget_and_serializes() {
        // Memory cap check: 120 TimelineSample points fit strictly under 4 KB.
        assert!(
            std::mem::size_of::<TimelineSample>() * MAX_TIMELINE_POINTS < 4096,
            "timeline storage exceeded 4 KB: {} bytes",
            std::mem::size_of::<TimelineSample>() * MAX_TIMELINE_POINTS
        );

        // Short 18-second session at ~60 fps -> 3 five-second samples + 1 trailing sample.
        let mut short = SessionTracker::new(1_700_000_000, 1111);
        short.record_vram_bytes(6_420 << 20);
        for sec in 0..18u64 {
            for _ in 0..60 {
                short.record_frame_at(16_300, false, sec);
            }
        }
        let m_short = short.metrics(18, 1_700_000_018);
        assert_eq!(m_short.timeline.len(), 4);
        assert_eq!(m_short.timeline[0].t_sec, 5);
        assert_eq!(m_short.timeline[1].t_sec, 10);
        assert_eq!(m_short.timeline[2].t_sec, 15);
        assert_eq!(m_short.timeline[3].t_sec, 18);
        assert_eq!(m_short.timeline[0].vram_mb, Some(6420));
        assert!((m_short.timeline[0].frame_ms - 16.3).abs() < 0.05);
        assert!((m_short.timeline[0].fps - (1000.0 / 16.3)).abs() < 0.1);

        let json = m_short.to_json();
        assert!(json.contains("\"timeline\": ["));
        assert!(json.contains("{ \"tSec\": 5, \"fps\": 61.3, \"frameMs\": 16.3, \"vramMb\": 6420 }"));
        assert!(!json.contains("NaN") && !json.contains("Inf"));

        // Long 2-hour session (7,200 seconds = 1,440 raw 5s ticks): in-memory timeline
        // compacts automatically, stays strictly <= 120 points, monotonic, and accurate.
        let mut long = SessionTracker::new(1_700_000_000, 2222);
        for sec in 1..=7_200u64 {
            // Alternate VRAM & FPS across session halves to verify downsampling preserves trends.
            let vram_mb = if sec <= 3_600 { 5_500u64 } else { 7_100u64 };
            long.record_vram_bytes(vram_mb << 20);
            let dt_us = if sec <= 3_600 { 16_000 } else { 20_000 };
            long.record_frame_at(dt_us, false, sec);
            assert!(long.timeline.len() <= MAX_TIMELINE_POINTS);
        }
        let m_long = long.metrics(7_200, 1_700_007_200);
        assert!(m_long.timeline.len() <= MAX_TIMELINE_POINTS);
        assert!(m_long.timeline.len() >= 60);
        for win in m_long.timeline.windows(2) {
            assert!(win[0].t_sec < win[1].t_sec, "non-monotonic timeline: {win:?}");
        }
        assert_eq!(m_long.timeline.first().unwrap().vram_mb, Some(5_500));
        assert_eq!(m_long.timeline.last().unwrap().vram_mb, Some(7_100));
        assert!((m_long.timeline.first().unwrap().frame_ms - 16.0).abs() < 0.1);
        assert!((m_long.timeline.last().unwrap().frame_ms - 20.0).abs() < 0.1);

        // Direct `downsample_timeline` check with null VRAM + NaN safety.
        let raw: Vec<TimelineSample> = (1..=300u64)
            .map(|i| TimelineSample {
                t_sec: i * 5,
                fps: 60.0,
                frame_ms: 16.667,
                vram_mb: if i % 10 == 0 { Some(6000 + i as u32) } else { None },
            })
            .collect();
        let ds = downsample_timeline(&raw, MAX_TIMELINE_POINTS);
        assert_eq!(ds.len(), MAX_TIMELINE_POINTS);
        assert_eq!(ds.last().unwrap().t_sec, 1500);
        for win in ds.windows(2) {
            assert!(win[0].t_sec < win[1].t_sec);
        }

        // Empty / null VRAM JSON serialization check.
        let mut no_vram = SessionTracker::new(100, 3333);
        no_vram.record_frame_at(16_667, false, 5);
        let j_null = no_vram.metrics(5, 105).to_json();
        assert!(j_null.contains("\"vramMb\": null"));
    }
}
