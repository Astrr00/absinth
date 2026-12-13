//! Local console achievement tracking (`larp_game::hooks::Achievements`,
//! `larp_game::achievements`): replaces `CAchievementMgr::UpdateReadState` and
//! `CAchievementMgr::UpdateAchievementProgress` so the title's own achievement
//! evaluator (`CAchievementTask`, including its cheat guard) updates and
//! unlocks all 55 Xbox Series X|S achievements offline, persists them to
//! `<LARP_DATA_DIR>/7952987A/achievements.json`, prints live updates for the
//! launcher, and shows a brief Xbox-style bottom toast via `larp_gpu::overlay`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use larp_game::achievements::{
    ACHIEVEMENTS, AchievementStore, COUNT, ascii_clean, compute_percent, compute_progress,
};
use larp_game::hooks::Achievements;
use larp_gpu::overlay::{self, Band, Panel, Row, Span, Tone};

/// Record stride and field offsets in `g_Achievements` (`title+0x7134028`).
const RECORD_BYTES: usize = 0x28;
const OFF_XBOX_ID: usize = 0x10;
const OFF_PERCENT: usize = 0x14;
const OFF_PROGRESS: usize = 0x18;
const OFF_MAX_PROGRESS: usize = 0x1C;
const OFF_UNLOCKED: usize = 0x20;
const STATE_READY: u32 = 6;

const TOAST_DURATION: Duration = Duration::from_secs(5);
const PROGRESS_FLUSH_INTERVAL: Duration = Duration::from_millis(750);

struct Context {
    spec: Achievements,
    base: usize,
    file: PathBuf,
}

struct RuntimeState {
    store: AchievementStore,
    dirty: bool,
    last_flush: Instant,
    toast_queue: VecDeque<usize>,
    active_toast_until: Option<Instant>,
}

static CTX: OnceLock<Context> = OnceLock::new();
static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
static NEEDS_TICK_WORK: AtomicBool = AtomicBool::new(false);

fn achievements_enabled() -> bool {
    match std::env::var("LARP_ACHIEVEMENTS").ok().as_deref().map(str::trim) {
        Some("0" | "off" | "false" | "no" | "OFF" | "FALSE" | "NO") => false,
        _ => true,
    }
}

fn sound_enabled_in(value: Option<&str>) -> bool {
    !matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("0" | "off" | "false" | "no")
    )
}

fn achievement_sound_enabled() -> bool {
    sound_enabled_in(std::env::var("LARP_ACHIEVEMENT_SOUND").ok().as_deref())
}

const CHIME_SAMPLE_RATE: u32 = 44_100;
const CHIME_SAMPLES: usize = 48_510; // ~1.10 seconds @ 44.1 kHz

fn synthesize_unlock_chime_wav() -> Vec<u8> {
    use std::f64::consts::TAU;

    let data_bytes = (CHIME_SAMPLES * 2) as u32;
    let riff_size = 36u32 + data_bytes;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format = 1
    wav.extend_from_slice(&1u16.to_le_bytes()); // channels = 1 (mono)
    wav.extend_from_slice(&CHIME_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(CHIME_SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let total_secs = CHIME_SAMPLES as f64 / f64::from(CHIME_SAMPLE_RATE);
    for i in 0..CHIME_SAMPLES {
        let t = i as f64 / f64::from(CHIME_SAMPLE_RATE);
        let mut sample = 0.0f64;

        // First chime note: B4 (493.88 Hz) with soft octave/fifth shimmer.
        if t < 0.55 {
            let env1 = (t / 0.008).min(1.0) * (-t * 6.5).exp();
            let fade1 = ((0.55 - t) / 0.03).clamp(0.0, 1.0);
            let tone1 = (TAU * 493.88 * t).sin()
                + 0.25 * (TAU * 987.77 * t).sin()
                + 0.08 * (TAU * 1481.65 * t).sin();
            sample += 0.45 * env1 * fade1 * tone1;
        }

        // Second chime note: E5 (659.25 Hz) + warm B5 (987.77 Hz) shimmer starting at 0.14s.
        if t >= 0.14 {
            let t2 = t - 0.14;
            let env2 = (t2 / 0.010).min(1.0) * (-t2 * 3.8).exp();
            let tail_fade = ((total_secs - t) / 0.06).clamp(0.0, 1.0);
            let tone2 = (TAU * 659.25 * t2).sin()
                + 0.35 * (TAU * 987.77 * t2).sin()
                + 0.12 * (TAU * 1318.51 * t2).sin();
            sample += 0.72 * env2 * tail_fade * tone2;
        }

        // Master gain keeps peak comfortably below +/-1.0 (zero clipping).
        let scaled = (sample * 0.34).clamp(-0.98, 0.98);
        let pcm = (scaled * f64::from(i16::MAX)).round() as i16;
        wav.extend_from_slice(&pcm.to_le_bytes());
    }
    wav
}

fn chime_wav() -> &'static [u8] {
    static CHIME_WAV: OnceLock<Vec<u8>> = OnceLock::new();
    CHIME_WAV.get_or_init(synthesize_unlock_chime_wav)
}

type PlaySoundWFn = unsafe extern "system" fn(*const u16, *mut std::ffi::c_void, u32) -> i32;

fn play_sound_fn() -> Option<PlaySoundWFn> {
    static PLAY_SOUND: OnceLock<Option<PlaySoundWFn>> = OnceLock::new();
    *PLAY_SOUND.get_or_init(|| {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
            fn GetProcAddress(
                module: *mut std::ffi::c_void,
                name: *const u8,
            ) -> *const std::ffi::c_void;
        }
        let dll: [u16; 10] = [
            b'w' as u16,
            b'i' as u16,
            b'n' as u16,
            b'm' as u16,
            b'm' as u16,
            b'.' as u16,
            b'd' as u16,
            b'l' as u16,
            b'l' as u16,
            0,
        ];
        // SAFETY: NUL-terminated UTF-16 DLL name; `winmm.dll` stays loaded for process lifetime.
        let module = unsafe { LoadLibraryW(dll.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: NUL-terminated ASCII symbol name matching Win32 `PlaySoundW`.
        let proc = unsafe { GetProcAddress(module, c"PlaySoundW".as_ptr().cast()) };
        if proc.is_null() {
            return None;
        }
        // SAFETY: verified non-null `PlaySoundW` entry point from `winmm.dll`.
        Some(unsafe { std::mem::transmute::<*const std::ffi::c_void, PlaySoundWFn>(proc) })
    })
}

fn play_unlock_chime() {
    if !achievement_sound_enabled() {
        return;
    }
    let Some(play_sound) = play_sound_fn() else {
        return;
    };
    let wav = chime_wav();
    const SND_MEMORY_ASYNC_NODEFAULT: u32 = 0x0000_0007; // SND_ASYNC | SND_NODEFAULT | SND_MEMORY
    // SAFETY: `wav` is `'static` (`OnceLock<Vec<u8>>`) valid for the entire process lifetime.
    unsafe {
        let _ = play_sound(
            wav.as_ptr().cast(),
            std::ptr::null_mut(),
            SND_MEMORY_ASYNC_NODEFAULT,
        );
    }
}

fn german_ui() -> bool {
    std::env::var("LARP_GAME_LANG")
        .ok()
        .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("de"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

struct TitleLock<'a>(&'a Context);

impl<'a> TitleLock<'a> {
    fn acquire(ctx: &'a Context) -> Self {
        type LockFn = unsafe extern "system" fn(usize);
        // SAFETY: `lock_fn` and `lock_object` are verified for this build, and
        // called only after `g_AchievementMgr` initialized `lock_object`.
        unsafe {
            let lock: LockFn = std::mem::transmute(ctx.base + ctx.spec.lock_fn);
            lock(ctx.base + ctx.spec.lock_object);
        }
        Self(ctx)
    }
}

impl Drop for TitleLock<'_> {
    fn drop(&mut self) {
        type UnlockFn = unsafe extern "system" fn(usize);
        // SAFETY: paired with `acquire` on the same recursive critical section.
        unsafe {
            let unlock: UnlockFn = std::mem::transmute(self.0.base + self.0.spec.unlock_fn);
            unlock(self.0.base + self.0.spec.lock_object);
        }
    }
}

/// Installs the offline console achievement hooks for `blake3_hex` mapped at `base`.
pub fn install(blake3_hex: &str, base: usize, file: PathBuf) {
    if !achievements_enabled() {
        tracing::info!("achievements: disabled via LARP_ACHIEVEMENTS=0");
        return;
    }
    let Some(spec) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.achievements) else {
        tracing::debug!("hook: none for this build (achievements)");
        return;
    };
    // Verify both entry signatures before modifying either function.
    let bytes = |rva: usize, n: usize| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) };
    if bytes(spec.update_read_state.rva, spec.update_read_state.entry.len()) != spec.update_read_state.entry {
        tracing::warn!(
            "hook: UpdateReadState at title+{:#x} does not match expected bytes (achievements)",
            spec.update_read_state.rva
        );
        return;
    }
    if bytes(spec.update_progress.rva, spec.update_progress.entry.len()) != spec.update_progress.entry {
        tracing::warn!(
            "hook: UpdateAchievementProgress at title+{:#x} does not match expected bytes (achievements)",
            spec.update_progress.rva
        );
        return;
    }

    let store = match AchievementStore::load_optional(&file) {
        Ok(mut s) => {
            if s.ensure_platinum(unix_now()) {
                let _ = s.save_atomic(&file);
            }
            s
        }
        Err(error) => {
            tracing::warn!(%error, path = %file.display(), "achievements: could not parse existing file; starting clean in memory");
            AchievementStore::default()
        }
    };
    let unlocked = store.unlocked_count();
    let score = store.earned_gamerscore();

    let _ = CTX.set(Context { spec, base, file: file.clone() });
    let _ = STATE.set(Mutex::new(RuntimeState {
        store,
        dirty: false,
        last_flush: Instant::now(),
        toast_queue: VecDeque::new(),
        active_toast_until: None,
    }));

    // SAFETY: both entry patterns were verified above and no title thread runs yet.
    if let Err(error) = unsafe {
        larp_loader::replace(
            base + spec.update_read_state.rva,
            spec.update_read_state.entry,
            update_read_state as *const () as usize,
        )
    } {
        tracing::warn!(%error, "hook: could not replace UpdateReadState (achievements)");
        return;
    }
    if let Err(error) = unsafe {
        larp_loader::replace(
            base + spec.update_progress.rva,
            spec.update_progress.entry,
            update_progress as *const () as usize,
        )
    } {
        tracing::warn!(%error, "hook: could not replace UpdateAchievementProgress (achievements)");
        return;
    }

    println!(
        "achievements   {unlocked}/{COUNT} unlocked ({score}G), file {}",
        file.display()
    );
    let mut reg = 0usize;
    let _ = larp_hle::modules::lifecycle::RegisterAppStateChangeNotification(
        Some(on_app_suspend),
        std::ptr::null_mut(),
        &raw mut reg,
    );
}

extern "system" fn on_app_suspend(quiesced: u8, _context: *mut std::ffi::c_void) {
    if quiesced != 0 {
        flush();
    }
}

/// Flushes any buffered sub-percent achievement progress on title exit.
pub fn flush() {
    let (Some(ctx), Some(lock)) = (CTX.get(), STATE.get()) else {
        return;
    };
    let mut rt = lock.lock().unwrap_or_else(|e| e.into_inner());
    if rt.dirty {
        if let Err(error) = rt.store.save_atomic(&ctx.file) {
            tracing::warn!(%error, "achievements: could not flush achievements.json on exit");
        } else {
            rt.dirty = false;
        }
    }
}

/// Syncs `store` into the title's 55-entry `g_Achievements` table while holding `TitleLock`.
unsafe fn sync_store_to_title(ctx: &Context, store: &AchievementStore) {
    let table = ctx.base + ctx.spec.table;
    for (i, (saved, meta)) in store.entries.iter().zip(ACHIEVEMENTS.iter()).enumerate() {
        let rec = table + i * RECORD_BYTES;
        // SAFETY: `g_Achievements` has 55 initialized 40-byte entries in states 1..=6.
        let title_xbox_id = unsafe { ((rec + OFF_XBOX_ID) as *const u32).read_unaligned() };
        if title_xbox_id != meta.xbox_id {
            continue;
        }
        let max_prog = unsafe { ((rec + OFF_MAX_PROGRESS) as *const u32).read_unaligned() }.max(1);
        if saved.unlocked {
            unsafe {
                ((rec + OFF_PERCENT) as *mut u32).write_unaligned(100);
                ((rec + OFF_PROGRESS) as *mut u32).write_unaligned(max_prog);
                ((rec + OFF_UNLOCKED) as *mut u8).write_unaligned(1);
            }
        } else if saved.progress > 0 || saved.percent > 0 {
            let cur_pct = unsafe { ((rec + OFF_PERCENT) as *const u32).read_unaligned() };
            let cur_prog = unsafe { ((rec + OFF_PROGRESS) as *const u32).read_unaligned() };
            unsafe {
                ((rec + OFF_PERCENT) as *mut u32).write_unaligned(cur_pct.max(saved.percent.min(99)));
                ((rec + OFF_PROGRESS) as *mut u32)
                    .write_unaligned(cur_prog.max(saved.progress.min(max_prog - 1)));
            }
        }
    }
}

fn build_toast_panel(index: usize) -> Panel {
    let meta = &ACHIEVEMENTS[index];
    let header = if german_ui() {
        "ERFOLG FREIGESCHALTET"
    } else {
        "ACHIEVEMENT UNLOCKED"
    };
    let title = ascii_clean(if german_ui() { meta.title_de } else { meta.title_en });
    let desc = ascii_clean(if german_ui() { meta.desc_de } else { meta.desc_en });
    let badge = if meta.gamerscore > 0 {
        format!("+{}G", meta.gamerscore)
    } else {
        String::from("100%")
    };
    let cols = (title.len().max(desc.len()).max(header.len() + badge.len() + 3) + 4).clamp(38, 68) as u16;
    let badge_col = cols.saturating_sub(badge.len() as u16 + 2);
    let trim = |s: String, limit: usize| {
        if s.len() <= limit {
            s
        } else {
            format!("{}...", &s[..limit.saturating_sub(3)])
        }
    };
    let max_text = usize::from(cols.saturating_sub(4));
    Panel {
        columns: cols,
        rows: vec![
            Row {
                band: Band::Plain,
                spans: vec![
                    Span { column: 2, text: header.into(), tone: Tone::Now },
                    Span { column: badge_col, text: badge, tone: Tone::Value },
                ],
            },
            Row {
                band: Band::Plain,
                spans: vec![Span { column: 2, text: trim(title, max_text), tone: Tone::Heading }],
            },
            Row {
                band: Band::Plain,
                spans: vec![Span { column: 2, text: trim(desc, max_text), tone: Tone::Dim }],
            },
        ],
    }
}

fn tick_work(ctx: &Context) {
    let Some(lock) = STATE.get() else {
        return;
    };
    let mut rt = lock.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();

    if rt.dirty && now.duration_since(rt.last_flush) >= PROGRESS_FLUSH_INTERVAL {
        if let Err(error) = rt.store.save_atomic(&ctx.file) {
            tracing::warn!(%error, "achievements: periodic progress save failed");
        } else {
            rt.dirty = false;
            rt.last_flush = now;
        }
    }

    if let Some(until) = rt.active_toast_until
        && now >= until
    {
        rt.active_toast_until = None;
        if let Some(next) = rt.toast_queue.pop_front() {
            overlay::show_toast(build_toast_panel(next));
            rt.active_toast_until = Some(now + TOAST_DURATION);
        } else {
            overlay::hide_toast();
        }
    } else if rt.active_toast_until.is_none()
        && let Some(next) = rt.toast_queue.pop_front()
    {
        overlay::show_toast(build_toast_panel(next));
        rt.active_toast_until = Some(now + TOAST_DURATION);
    }

    if !rt.dirty && rt.active_toast_until.is_none() && rt.toast_queue.is_empty() {
        NEEDS_TICK_WORK.store(false, Ordering::Release);
    }
}

/// Replacement for `CAchievementMgr::UpdateReadState` (`title+0x1B6_F320`).
extern "system" fn update_read_state() {
    let Some(ctx) = CTX.get() else {
        return;
    };
    let state_ptr = (ctx.base + ctx.spec.read_state) as *mut u32;
    // SAFETY: `g_AchievementMgrState` is a mapped u32 global in `.data`.
    let state = unsafe { state_ptr.read_unaligned() };
    // States 1..=5 are the read/sync pipeline (`dec eax; cmp eax, 4; jbe`);
    // state 0 is pre-init/post-shutdown and state 6 is ready/idle.
    if (1..=5).contains(&state) {
        let _guard = TitleLock::acquire(ctx);
        let cur = unsafe { state_ptr.read_unaligned() };
        if (1..=5).contains(&cur) {
            if let Some(lock) = STATE.get() {
                let rt = lock.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: `TitleLock` is held and `CAchievementMgr` initialized `g_Achievements` before entering state 1.
                unsafe { sync_store_to_title(ctx, &rt.store) };
            }
            unsafe { state_ptr.write_unaligned(STATE_READY) };
        }
    }
    if NEEDS_TICK_WORK.load(Ordering::Acquire) {
        tick_work(ctx);
    }
}

/// Replacement for `CAchievementMgr::UpdateAchievementProgress` (`title+0x220_C390`).
extern "system" fn update_progress(index: i32, current: f32, max: f32, _flags: u32) -> bool {
    let (Some(ctx), Some(lock)) = (CTX.get(), STATE.get()) else {
        return false;
    };
    let _guard = TitleLock::acquire(ctx);
    if !(0..COUNT as i32).contains(&index) {
        return false;
    }
    let idx = index as usize;
    let rec = ctx.base + ctx.spec.table + idx * RECORD_BYTES;
    // SAFETY: `TitleLock` is held and `0 <= idx < 55`.
    let max_prog = unsafe { ((rec + OFF_MAX_PROGRESS) as *const u32).read_unaligned() }.max(1);
    let percent = compute_percent(current, max);
    let progress = compute_progress(current, max, max_prog, percent);

    let cur_pct = unsafe { ((rec + OFF_PERCENT) as *const u32).read_unaligned() };
    let cur_prog = unsafe { ((rec + OFF_PROGRESS) as *const u32).read_unaligned() };
    let cur_unlocked = unsafe { ((rec + OFF_UNLOCKED) as *const u8).read_unaligned() } & 1 != 0;

    if percent >= 100 && !cur_unlocked {
        unsafe {
            ((rec + OFF_PERCENT) as *mut u32).write_unaligned(100);
            ((rec + OFF_PROGRESS) as *mut u32).write_unaligned(max_prog);
            ((rec + OFF_UNLOCKED) as *mut u8).write_unaligned(1);
        }
    } else if !cur_unlocked {
        if percent > cur_pct {
            unsafe { ((rec + OFF_PERCENT) as *mut u32).write_unaligned(percent.min(99)) };
        }
        if progress > cur_prog {
            unsafe { ((rec + OFF_PROGRESS) as *mut u32).write_unaligned(progress.min(max_prog - 1)) };
        }
    }

    let now_unix = unix_now();
    let play_chime = {
        let mut rt = lock.lock().unwrap_or_else(|e| e.into_inner());
        let prev_pct = rt.store.entries[idx].percent;
        let Some(outcome) = rt.store.apply_update(idx, current, max, max_prog, now_unix) else {
            return true;
        };

        if outcome.platinum_unlocked {
            let plat_rec = ctx.base + ctx.spec.table;
            unsafe {
                ((plat_rec + OFF_PERCENT) as *mut u32).write_unaligned(100);
                ((plat_rec + OFF_PROGRESS) as *mut u32).write_unaligned(1);
                ((plat_rec + OFF_UNLOCKED) as *mut u8).write_unaligned(1);
            }
        }

        if outcome.changed {
            let immediate = outcome.newly_unlocked
                || outcome.platinum_unlocked
                || max_prog <= 500
                || rt.store.entries[idx].percent != prev_pct
                || rt.last_flush.elapsed() >= PROGRESS_FLUSH_INTERVAL;

            if immediate {
                if let Err(error) = rt.store.save_atomic(&ctx.file) {
                    tracing::warn!(%error, "achievements: could not save achievements.json");
                    rt.dirty = true;
                } else {
                    rt.dirty = false;
                    rt.last_flush = Instant::now();
                }
            } else {
                rt.dirty = true;
            }

            if outcome.newly_unlocked {
                let meta = &ACHIEVEMENTS[idx];
                println!(
                    "achievement    unlocked #{} {} (+{}G)",
                    meta.xbox_id, meta.title_en, meta.gamerscore
                );
                rt.toast_queue.push_back(idx);
            } else if rt.store.entries[idx].percent != prev_pct || max_prog <= 500 {
                let meta = &ACHIEVEMENTS[idx];
                let p = rt.store.entries[idx].progress;
                println!(
                    "achievement    progress #{} {} ({}/{})",
                    meta.xbox_id, meta.title_en, p, max_prog
                );
            }

            if outcome.platinum_unlocked && idx != 0 {
                let plat = &ACHIEVEMENTS[0];
                println!(
                    "achievement    unlocked #{} {} (100%)",
                    plat.xbox_id, plat.title_en
                );
                rt.toast_queue.push_back(0);
            }

            if !rt.toast_queue.is_empty() && rt.active_toast_until.is_none() {
                if let Some(first) = rt.toast_queue.pop_front() {
                    overlay::show_toast(build_toast_panel(first));
                    rt.active_toast_until = Some(Instant::now() + TOAST_DURATION);
                }
            }
            if rt.dirty || rt.active_toast_until.is_some() || !rt.toast_queue.is_empty() {
                NEEDS_TICK_WORK.store(true, Ordering::Release);
            }
        }

        outcome.newly_unlocked || outcome.platinum_unlocked
    };
    drop(_guard);
    if play_chime {
        play_unlock_chime();
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_panel_is_printable_ascii_and_respects_column_bounds() {
        for idx in 0..COUNT {
            let panel = build_toast_panel(idx);
            assert!((38..=68).contains(&panel.columns));
            assert_eq!(panel.rows.len(), 3);
            for row in &panel.rows {
                for span in &row.spans {
                    assert!(span.text.bytes().all(|b| (0x20..=0x7E).contains(&b)));
                    assert!(usize::from(span.column) + span.text.len() <= usize::from(panel.columns));
                }
            }
        }
    }

    #[test]
    fn unlock_chime_wav_has_valid_pcm_header_and_nonzero_unclipped_samples() {
        let wav = chime_wav();
        assert_eq!(wav.len(), 44 + CHIME_SAMPLES * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + (CHIME_SAMPLES * 2) as u32);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 44_100);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 88_200);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), (CHIME_SAMPLES * 2) as u32);

        let mut max_abs = 0i32;
        for chunk in wav[44..].chunks_exact(2) {
            let sample = i32::from(i16::from_le_bytes([chunk[0], chunk[1]]));
            max_abs = max_abs.max(sample.abs());
        }
        assert!(max_abs > 1_000, "chime audio is too quiet: {max_abs}");
        assert!(max_abs < i32::from(i16::MAX), "chime audio clipped: {max_abs}");
    }

    #[test]
    fn achievement_sound_env_parsing_defaults_on_and_respects_off_words() {
        for on in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("yes"), Some(" TRUE ")] {
            assert!(sound_enabled_in(on), "{on:?} should enable sound");
        }
        for off in [Some("0"), Some("off"), Some("false"), Some("no"), Some(" OFF "), Some("False"), Some("NO")] {
            assert!(!sound_enabled_in(off), "{off:?} should disable sound");
        }
    }
}
