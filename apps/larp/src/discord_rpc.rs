//! Background Discord Rich Presence worker (`larp_game::discord_rpc`):
//! connects to the local Discord desktop client over Windows Named Pipes
//! (`\\.\pipe\discord-ipc-0`..`9`) with zero external Cargo crates, handles
//! `PING`/`PONG` and `CLOSE 4000`, reconnects with exponential backoff when
//! Discord starts or restarts, deduplicates/rate-limits updates, and clears
//! presence cleanly on both normal exit and window-close suspend.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use larp_game::discord_rpc::{
    ActivityKind, ActivityPayload, Character, DEFAULT_MIN_UPDATE_INTERVAL, GameMode, IpcReply,
    MAX_WANTED_LEVEL, Opcode, PresenceLocale, PresenceSnapshot, PresenceThrottle, TravelMode,
    clamp_discord_field, detect_locale, encode_handshake, encode_set_activity, format_activity,
    parse_ipc_reply, resolve_app_id, rpc_enabled,
};
use larp_game::hooks::Presence;

const BACKOFF_SCHEDULE: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECTED_POLL_INTERVAL: Duration = Duration::from_millis(250);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(150);
const SAMPLE_INTERVAL_MS: u64 = 750;
const MAX_GXT_STRING_BYTES: usize = 256;

// Built-in Rich Presence singleton (`CNetworkPresence`, verified in build b99f876b).
const RP_OFF_TEMPLATE: usize = 0x00;
const RP_OFF_COUNT: usize = 0x10;
const RP_OFF_FIELDS: usize = 0x14;
const RP_MAX_FIELDS: usize = 4;

const TEMPLATE_MENU: u32 = 0x4FA8_C8C7;
const TEMPLATE_ACTIVITY: u32 = 0x7C0E_A085;

const FIELD_PED: u32 = 0x133D_3539;
const FIELD_CHAPTER: u32 = 0x8141_E5E4;
const FIELD_ACTIVITY: u32 = 0xD983_A829;

const VAL_PR_JASON: u32 = 0xBE28_B65E;
const VAL_PR_LUCIA: u32 = 0x188B_78E7;
const VAL_PR_JASON_AND_LUCIA: u32 = 0x0AF1_033C;

const VAL_PR_CHAPTER1: u32 = 0x1136_626E;
const VAL_PR_CHAPTER2: u32 = 0xFF7D_3EFC;
const VAL_PR_CHAPTER3: u32 = 0xEEAA_9D57;
const VAL_PR_CHAPTER4: u32 = 0xDCC7_F992;
const VAL_PR_CHAPTER5: u32 = 0xCA1C_D43C;

const VAL_PR_RACING: u32 = 0xBB9E_9DC9;
const VAL_PR_SHOPPING: u32 = 0x7D79_7E4A;
const VAL_PR_IDLE: u32 = 0xC63D_60D8;

// Generic zone hashes deprioritized at level 5 when level 6 resolves (`title+0x226_4C40`).
const ZONE_FALLBACK_HASH_A: u32 = 0x3D22_D248;
const ZONE_FALLBACK_HASH_B: u32 = 0x19D1_F577;

// PED / Vehicle ECS constants (matching `crates/larp-hle/src/vehicle.rs`).
const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_FFFF;
const PED_HANDLE_TYPE_MASK: u32 = 0x003E_0000;
const PED_HANDLE_TYPE_VALUE: u32 = 0x0006_0000;
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1DC;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
const VEH_TYPE_BOAT_MASK: u32 = 0x0E00;

const PED_COMP_PROFILE: usize = 0x12;
const PED_COMP_SWIMMING: usize = 0x32;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_COMP_WANTED: usize = 0x4A;

const PED_IN_VEHICLE_BIT: u32 = 0x20;
const PED_SWIMMING_BIT: u8 = 0x40;

const CHAR_PROFILE_JASON: u32 = 0x257E_5BAC;
const CHAR_PROFILE_LUCIA: u32 = 0x2FE5_AF54;
const CHAR_MODEL_JASON: u64 = 0xFBF1_DAE4_1545_B75D;
const CHAR_MODEL_LUCIA: u64 = 0x6B13_B6B4_3F95_9856;

// Telemetry context (`u64 [telemetry_ctx]`) & MissionMetadataTable (`u64 [mission_metadata_table]`).
const TELEM_OFF_MISSION_ID: u64 = 0x190;
const TELEM_OFF_ALT_HASH: u64 = 0x1C0;
const MISSION_TBL_OFF_ENTRIES: u64 = 0x20;
const MISSION_TBL_OFF_COUNT: u64 = 0x28;
const MISSION_TBL_MAX_COUNT: usize = 1024;
const MISSION_ENTRY_OFF_ID: u64 = 0x08;
const MISSION_ENTRY_OFF_NAME_HASH: u64 = 0x0C;
const MISSION_ID_MASK: u32 = 0x3FF;
const MISSION_ID_MAX: u64 = 0x3FF;

struct HookContext {
    spec: Presence,
    base: usize,
    weather_clock_rva: Option<usize>,
}

/// Live ambient world metadata decoded alongside [`PresenceSnapshot`] for
/// Discord Rich Presence v2 (in-game clock time-of-day and active weather).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct WorldAmbientInfo {
    clock_hm: Option<(u8, u8)>,
    weather_en: Option<&'static str>,
}

struct SampledTitleState {
    snapshot: PresenceSnapshot,
    ambient: WorldAmbientInfo,
    coords: Option<[f32; 3]>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct GameDateTime {
    weekday: i32,
    day: i32,
    month: i32,
    year: i32,
    hour: i32,
    minute: i32,
    second: i32,
    ms: i32,
}

static RUNTIME: OnceLock<Arc<RpcRuntime>> = OnceLock::new();
static HOOK_CTX: OnceLock<HookContext> = OnceLock::new();
static SAMPLE_EPOCH: OnceLock<Instant> = OnceLock::new();
static LAST_SAMPLE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_CHAPTER: AtomicU8 = AtomicU8::new(0);
static LAST_CLEAN_HUD_GAMEPLAY: AtomicBool = AtomicBool::new(true);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn default_pipe_names() -> Vec<String> {
    (0..10)
        .map(|idx| format!(r"\\.\pipe\discord-ipc-{idx}"))
        .collect()
}

fn short_pipe_name(path: &str) -> &str {
    path.strip_prefix(r"\\.\pipe\").unwrap_or(path)
}

#[derive(Clone)]
struct WorkerConfig {
    app_id: String,
    locale: PresenceLocale,
    pipe_names: Vec<String>,
    min_update_interval: Duration,
    backoff_schedule: &'static [Duration],
    handshake_timeout: Duration,
    poll_interval: Duration,
    log_stdout: bool,
}

struct SharedState {
    latest: PresenceSnapshot,
    ambient: WorldAmbientInfo,
    generation: u64,
    shutdown: bool,
    finished: bool,
}

struct RpcRuntime {
    shared: Mutex<SharedState>,
    wake: Condvar,
    shutdown_flag: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl RpcRuntime {
    fn start(cfg: WorkerConfig) -> Arc<Self> {
        let rt = Arc::new(Self {
            shared: Mutex::new(SharedState {
                latest: PresenceSnapshot::default(),
                ambient: WorldAmbientInfo::default(),
                generation: 1,
                shutdown: false,
                finished: false,
            }),
            wake: Condvar::new(),
            shutdown_flag: AtomicBool::new(false),
            thread: Mutex::new(None),
        });
        let worker_rt = Arc::clone(&rt);
        match thread::Builder::new()
            .name("larp-discord-rpc".into())
            .spawn(move || run_worker(worker_rt, cfg))
        {
            Ok(handle) => {
                *rt.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            }
            Err(error) => {
                tracing::warn!(%error, "discord: could not spawn background RPC thread");
                let mut state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
                state.finished = true;
            }
        }
        rt
    }

    #[cfg(test)]
    fn update(&self, snapshot: PresenceSnapshot) {
        self.update_with_ambient(snapshot, WorldAmbientInfo::default());
    }

    fn update_with_ambient(&self, snapshot: PresenceSnapshot, ambient: WorldAmbientInfo) {
        if self.shutdown_flag.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return;
        }
        state.latest = snapshot;
        state.ambient = ambient;
        state.generation = state.generation.wrapping_add(1);
        self.wake.notify_one();
    }

    fn shutdown_bounded(&self, timeout: Duration) {
        self.shutdown_flag.store(true, Ordering::Release);
        {
            let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            self.wake.notify_all();
            let deadline = Instant::now() + timeout;
            while !state.finished {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                if remaining.is_zero() {
                    break;
                }
                let (guard, wait_res) = self
                    .wake
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                state = guard;
                if wait_res.timed_out() && !state.finished {
                    break;
                }
            }
        }
        let finished = self.shared.lock().unwrap_or_else(|e| e.into_inner()).finished;
        if finished
            && let Some(handle) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            let _ = handle.join();
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.shutdown_flag.load(Ordering::Acquire)
    }
}

/// Starts the background Discord Rich Presence worker unless disabled via
/// `LARP_DISCORD_RPC=0`, and replaces `CNetworkPresence::Update` when verified
/// build hooks are provided so live gameplay state feeds Rich Presence, the
/// optional F9 location row, photo district tagging, and Clean HUD pause auto-reveal.
pub fn install(base: usize, presence_hooks: Option<&Presence>, weather_clock_rva: Option<usize>) {
    if rpc_enabled() {
        if RUNTIME.get().is_none() {
            let (app_id, fell_back) = resolve_app_id();
            if fell_back {
                tracing::warn!(
                    app_id = %app_id,
                    "discord: invalid LARP_DISCORD_APP_ID; falling back to built-in app id"
                );
            }
            let locale = detect_locale();
            let cfg = WorkerConfig {
                app_id: app_id.clone(),
                locale,
                pipe_names: default_pipe_names(),
                min_update_interval: DEFAULT_MIN_UPDATE_INTERVAL,
                backoff_schedule: BACKOFF_SCHEDULE,
                handshake_timeout: HANDSHAKE_TIMEOUT,
                poll_interval: CONNECTED_POLL_INTERVAL,
                log_stdout: true,
            };
            let rt = RpcRuntime::start(cfg);
            if RUNTIME.set(rt).is_ok() {
                println!("discord        enabled (app {app_id})");
                let mut reg = 0usize;
                let _ = larp_hle::modules::lifecycle::RegisterAppStateChangeNotification(
                    Some(on_app_suspend),
                    std::ptr::null_mut(),
                    &raw mut reg,
                );
            }
        }
    } else {
        tracing::info!("discord: disabled via LARP_DISCORD_RPC=0 (live location/photo sampler stays active)");
    }

    if HOOK_CTX.get().is_some() {
        return;
    }
    let Some(&spec) = presence_hooks else {
        tracing::debug!("hook: none for this build (discord presence); using basic session presence");
        return;
    };
    // SAFETY: mapped image for this build before title threads start.
    let entry_bytes = unsafe {
        std::slice::from_raw_parts(
            (base + spec.update_presence.rva) as *const u8,
            spec.update_presence.entry.len(),
        )
    };
    if entry_bytes != spec.update_presence.entry {
        tracing::warn!(
            "hook: CNetworkPresence::Update at title+{:#x} does not match expected bytes (discord presence)",
            spec.update_presence.rva
        );
        return;
    }
    let _ = SAMPLE_EPOCH.set(Instant::now());
    let _ = HOOK_CTX.set(HookContext {
        spec,
        base,
        weather_clock_rva,
    });
    // SAFETY: entry bytes verified above and no title thread runs yet.
    match unsafe {
        larp_loader::replace(
            base + spec.update_presence.rva,
            spec.update_presence.entry,
            update_presence_hook as *const () as usize,
        )
    } {
        Ok(()) => tracing::info!(
            "hook: CNetworkPresence::Update at title+{:#x} hooked for live presence, F9 location, and photo tagging",
            spec.update_presence.rva
        ),
        Err(error) => tracing::warn!(
            %error,
            "hook: could not replace CNetworkPresence::Update (discord presence); using basic session presence"
        ),
    }
}

extern "system" fn on_app_suspend(quiesced: u8, _context: *mut std::ffi::c_void) {
    if quiesced != 0 {
        shutdown();
    }
}

/// Publishes the latest gameplay state snapshot to the background RPC thread.
/// Lock-brief and non-blocking: safe to invoke from title threads without pipe I/O.
fn update_with_ambient(snapshot: PresenceSnapshot, ambient: WorldAmbientInfo) {
    if let Some(rt) = RUNTIME.get() {
        rt.update_with_ambient(snapshot, ambient);
    }
}

/// Clears Rich Presence and shuts down the background IPC worker (bounded to `<= 150ms`).
pub fn shutdown() {
    larp_gpu::overlay::set_live_location("", None);
    larp_hle::set_current_photo_district("");
    if let Some(rt) = RUNTIME.get() {
        rt.shutdown_bounded(SHUTDOWN_TIMEOUT);
    }
}

// ---------------------------------------------------------------------------
// Live title-thread state sampler (never invoked from the background IPC thread)
// ---------------------------------------------------------------------------

struct TitleLock<'a> {
    ctx: &'a HookContext,
    lock_rva: usize,
}

impl<'a> TitleLock<'a> {
    /// # Safety
    /// Must run on a title thread with valid `gs:[0x58]` static TLS, and must never
    /// be nested with another title lock (`presence_lock`, `zone_lock`, or `TheText::Get`).
    unsafe fn acquire(ctx: &'a HookContext, lock_rva: usize) -> Self {
        type LockFn = unsafe extern "system" fn(usize);
        // SAFETY: verified recursive critical-section helper for this build.
        unsafe {
            let lock: LockFn = std::mem::transmute(ctx.base + ctx.spec.lock_fn);
            lock(ctx.base + lock_rva);
        }
        Self { ctx, lock_rva }
    }
}

impl Drop for TitleLock<'_> {
    fn drop(&mut self) {
        type UnlockFn = unsafe extern "system" fn(usize);
        // SAFETY: paired with `acquire` on the same recursive critical section.
        unsafe {
            let unlock: UnlockFn = std::mem::transmute(self.ctx.base + self.ctx.spec.unlock_fn);
            unlock(self.ctx.base + self.lock_rva);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ZoneInfo {
    zone_id: u32,
    label_hash: u32,
    _unk: u32,
    level: u32,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RichPresenceInfo {
    is_menu_template: bool,
    character: Option<Character>,
    chapter: Option<u8>,
    activity: Option<ActivityKind>,
}

fn decode_rich_presence(template_hash: u32, fields: &[(u32, u32)]) -> RichPresenceInfo {
    let mut info = RichPresenceInfo {
        is_menu_template: template_hash == TEMPLATE_MENU,
        ..Default::default()
    };
    for &(field_hash, value_hash) in fields {
        match field_hash {
            FIELD_PED => {
                info.character = match value_hash {
                    VAL_PR_JASON => Some(Character::Jason),
                    VAL_PR_LUCIA => Some(Character::Lucia),
                    VAL_PR_JASON_AND_LUCIA => Some(Character::JasonAndLucia),
                    _ => info.character,
                };
            }
            FIELD_CHAPTER => {
                info.chapter = match value_hash {
                    VAL_PR_CHAPTER1 => Some(1),
                    VAL_PR_CHAPTER2 => Some(2),
                    VAL_PR_CHAPTER3 => Some(3),
                    VAL_PR_CHAPTER4 => Some(4),
                    VAL_PR_CHAPTER5 => Some(5),
                    _ => info.chapter,
                };
            }
            FIELD_ACTIVITY if template_hash == TEMPLATE_ACTIVITY => {
                info.activity = match value_hash {
                    VAL_PR_RACING => Some(ActivityKind::Racing),
                    VAL_PR_SHOPPING => Some(ActivityKind::Shopping),
                    VAL_PR_IDLE => Some(ActivityKind::Idle),
                    _ => info.activity,
                };
            }
            _ => {}
        }
    }
    info
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

fn ptr_ok_byte(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0
}

fn classify_vehicle_travel(veh_type: Option<u32>) -> TravelMode {
    match veh_type {
        Some(t) if t <= 31 && (VEH_TYPE_AIRCRAFT_MASK >> t) & 1 != 0 => TravelMode::Flying,
        Some(t) if t <= 31 && (VEH_TYPE_BOAT_MASK >> t) & 1 != 0 => TravelMode::Boating,
        _ => TravelMode::Driving,
    }
}

/// Safely reads a NUL-terminated UTF-8 C string bounded to `max_bytes`, returning `None`
/// for null/invalid pointers or empty/whitespace-only text.
unsafe fn read_bounded_cstr(ptr: *const u8, max_bytes: usize) -> Option<String> {
    if ptr.is_null() || !ptr_ok_byte(ptr as u64) || max_bytes == 0 {
        return None;
    }
    let mut len = 0usize;
    while len < max_bytes {
        // SAFETY: non-null, user-space pointer returned by `TheText::Get`, bounded to `max_bytes`.
        let b = unsafe { ptr.add(len).read() };
        if b == 0 {
            break;
        }
        len += 1;
    }
    if len == 0 {
        return None;
    }
    // SAFETY: `len <= max_bytes` bytes read above from the same valid string.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf8_lossy(slice);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn is_generic_zone_hash(hash: u32) -> bool {
    matches!(hash, ZONE_FALLBACK_HASH_A | ZONE_FALLBACK_HASH_B)
}

/// Selects `(district, region)` from zone levels `1..=6` following the title's hierarchy
/// (`5` = neighborhood/district with fallback to `6` on generic hashes, `4..=1` = region).
fn pick_district_and_region(
    hashes: &[u32; 7],
    labels: &[Option<String>; 7],
) -> (Option<String>, Option<String>) {
    let l5 = labels[5].as_deref();
    let l6 = labels[6].as_deref();
    let mut district = match (l5, l6) {
        (Some(_), Some(s6)) if is_generic_zone_hash(hashes[5]) => Some(s6.to_owned()),
        (Some(s5), _) => Some(s5.to_owned()),
        (None, Some(s6)) => Some(s6.to_owned()),
        (None, None) => None,
    };

    let mut region = None;
    for level in [4usize, 3, 2, 1] {
        let Some(text) = labels[level].as_deref() else {
            continue;
        };
        if district.is_none() {
            district = Some(text.to_owned());
            continue;
        }
        if !district
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case(text))
        {
            region = Some(text.to_owned());
            break;
        }
    }
    (district, region)
}

unsafe fn ped_comp_with_size(
    ctx: &HookContext,
    ped_handle: u32,
    comp_id: usize,
) -> Option<(u64, u64)> {
    if (ped_handle & PED_HANDLE_TYPE_MASK) != PED_HANDLE_TYPE_VALUE {
        return None;
    }
    let ent_idx = (ped_handle & INVALID_HANDLE_IDX) as usize;
    if ent_idx >= 0x1_0000 {
        return None;
    }
    // SAFETY: `.data` globals of retail build 1.0.2.1; every indirect pointer is validated.
    unsafe {
        let stride = ((ctx.base + ctx.spec.ped_comp_stride) as *const u32).read_unaligned() as usize;
        let map = ((ctx.base + ctx.spec.ped_comp_map) as *const u64).read_unaligned();
        let pools = ((ctx.base + ctx.spec.ped_comp_pools) as *const u64).read_unaligned();
        if stride == 0
            || stride > 0x400
            || comp_id >= stride
            || !ptr_ok_u16(map)
            || !ptr_ok(pools)
        {
            return None;
        }
        let slot = (map as *const u16)
            .add(ent_idx * stride + comp_id)
            .read_unaligned();
        if slot == 0xFFFF {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some((comp, elem_size))
    }
}

unsafe fn read_character(
    ctx: &HookContext,
    player: u64,
    ped_handle: u32,
    fallback: Option<Character>,
) -> Option<Character> {
    // Primary: PED ECS comp `0x12` -> `[+0x88]` profile -> `[+0x118]` character hash.
    if let Some((comp, elem_size)) = unsafe { ped_comp_with_size(ctx, ped_handle, PED_COMP_PROFILE) }
        && elem_size >= 0x90
    {
        let prof = unsafe { ((comp + 0x88) as *const u64).read_unaligned() };
        if ptr_ok(prof) {
            let id = unsafe { ((prof + 0x118) as *const u32).read_unaligned() };
            match id {
                CHAR_PROFILE_JASON => return Some(Character::Jason),
                CHAR_PROFILE_LUCIA => return Some(Character::Lucia),
                _ => {}
            }
        }
    }
    // Fallback 1: `[ped + 0x20]` model info -> `[+0x60]` model hash.
    let model_info = unsafe { ((player + 0x20) as *const u64).read_unaligned() };
    if ptr_ok(model_info) {
        let hash = unsafe { ((model_info + 0x60) as *const u64).read_unaligned() };
        match hash {
            CHAR_MODEL_JASON => return Some(Character::Jason),
            CHAR_MODEL_LUCIA => return Some(Character::Lucia),
            _ => {}
        }
    }
    fallback
}

unsafe fn read_wanted_level(ctx: &HookContext, ped_handle: u32) -> u8 {
    if let Some((comp, elem_size)) = unsafe { ped_comp_with_size(ctx, ped_handle, PED_COMP_WANTED) }
        && elem_size >= 0x5F30
    {
        let raw = unsafe { ((comp + 0x5F2C) as *const u32).read_unaligned() };
        return raw.min(u32::from(MAX_WANTED_LEVEL)) as u8;
    }
    0
}

unsafe fn read_vehicle_ptr(ctx: &HookContext, ped_handle: u32) -> Option<u64> {
    if let Some((comp, elem_size)) = unsafe { ped_comp_with_size(ctx, ped_handle, PED_COMP_VEHICLE) }
        && elem_size >= 0x8A0
    {
        let flags = unsafe { ((comp + 0x10) as *const u32).read_unaligned() };
        let veh = unsafe { ((comp + 0x898) as *const u64).read_unaligned() } & !0x0F;
        if flags & PED_IN_VEHICLE_BIT != 0
            && ptr_ok(veh)
            && unsafe { ((veh + 0x30) as *const u8).read() } == ENTITY_TYPE_VEHICLE
        {
            return Some(veh);
        }
    }
    if let Some((comp, elem_size)) = unsafe { ped_comp_with_size(ctx, ped_handle, PED_COMP_VEH_ALT) }
        && elem_size >= 0xDB3
    {
        let flag = unsafe { ((comp + 0xDB2) as *const u8).read() };
        if flag & 1 != 0 {
            let veh = unsafe { ((comp + 0xDA0) as *const u64).read_unaligned() } & !0x0F;
            if ptr_ok(veh)
                && unsafe { ((veh + 0x30) as *const u8).read() } == ENTITY_TYPE_VEHICLE
            {
                return Some(veh);
            }
        }
    }
    None
}

unsafe fn read_travel_mode(ctx: &HookContext, ped_handle: u32) -> TravelMode {
    if let Some(veh) = unsafe { read_vehicle_ptr(ctx, ped_handle) } {
        let model_info = unsafe { ((veh + 0x20) as *const u64).read_unaligned() };
        let veh_type = if ptr_ok(model_info)
            && (unsafe { ((model_info + 0x99) as *const u8).read() } & MODEL_TYPE_MASK)
                == MODEL_TYPE_VEHICLE
        {
            Some(unsafe { ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned() })
        } else {
            None
        };
        return classify_vehicle_travel(veh_type);
    }
    if let Some((comp, elem_size)) = unsafe { ped_comp_with_size(ctx, ped_handle, PED_COMP_SWIMMING) }
        && elem_size >= 0x235
    {
        let flags = unsafe { ((comp + 0x234) as *const u8).read() };
        if flags & PED_SWIMMING_BIT != 0 {
            return TravelMode::Swimming;
        }
    }
    TravelMode::OnFoot
}

unsafe fn lookup_mission_label_hash(table_ptr: u64, mission_id: u32) -> Option<u32> {
    if !ptr_ok(table_ptr) || mission_id == 0 || mission_id > MISSION_ID_MASK {
        return None;
    }
    // SAFETY: `MissionMetadataTable` read on main title thread; every pointer is validated.
    unsafe {
        let entries = ((table_ptr + MISSION_TBL_OFF_ENTRIES) as *const u64).read_unaligned();
        let count = usize::from(((table_ptr + MISSION_TBL_OFF_COUNT) as *const u16).read_unaligned())
            .min(MISSION_TBL_MAX_COUNT);
        if !ptr_ok(entries) || count == 0 {
            return None;
        }
        for i in 0..count {
            let entry = ((entries + (i * 8) as u64) as *const u64).read_unaligned();
            if !ptr_ok(entry) {
                continue;
            }
            let id = ((entry + MISSION_ENTRY_OFF_ID) as *const u32).read_unaligned() & MISSION_ID_MASK;
            if id == mission_id {
                let hash = ((entry + MISSION_ENTRY_OFF_NAME_HASH) as *const u32).read_unaligned();
                return (hash != 0).then_some(hash);
            }
        }
    }
    None
}

unsafe fn resolve_active_mission(
    on_mission: bool,
    telemetry_ctx_ptr: u64,
    mission_table_ptr: u64,
    text_get: unsafe extern "system" fn(u32, bool) -> *const u8,
) -> Option<String> {
    if !on_mission || !ptr_ok(telemetry_ctx_ptr) {
        return None;
    }
    let resolve_hash = |hash: u32| -> Option<String> {
        if hash == 0 {
            return None;
        }
        // SAFETY: `TheText::Get(hash, false)` returns NULL on miss with zero side effects.
        let ptr = unsafe { text_get(hash, false) };
        unsafe { read_bounded_cstr(ptr, MAX_GXT_STRING_BYTES) }
    };

    // SAFETY: pointer-checked telemetry context (`0x1D8` B) on the main title thread.
    let raw_id = unsafe { ((telemetry_ctx_ptr + TELEM_OFF_MISSION_ID) as *const u64).read_unaligned() };
    let alt_hash = unsafe { ((telemetry_ctx_ptr + TELEM_OFF_ALT_HASH) as *const u32).read_unaligned() };

    if (1..=MISSION_ID_MAX).contains(&raw_id) {
        if let Some(label_hash) = unsafe { lookup_mission_label_hash(mission_table_ptr, raw_id as u32) }
            && let Some(title) = resolve_hash(label_hash)
        {
            return Some(title);
        }
    } else if raw_id != 0 {
        let low32 = raw_id as u32;
        if let Some(title) = resolve_hash(low32) {
            return Some(title);
        }
    }

    if alt_hash != 0
        && alt_hash != (raw_id as u32)
        && let Some(title) = resolve_hash(alt_hash)
    {
        return Some(title);
    }
    None
}

/// Decodes retail GTA VI 1.0.2.1's 16-byte sector-relative entity position
/// (`[CEntity + 0x70]`, verified via `GET_ENTITY_COORDS` -> `0x3501b0` -> `0x4dc3790`):
/// `world_x = sector_x * 32.0 + local_x`, `world_y = sector_y * 32.0 + local_y`, `world_z = z`.
fn decode_sector_world_coords(
    local_x: f32,
    local_y: f32,
    world_z: f32,
    sector_x: i16,
    sector_y: i16,
) -> Option<[f32; 3]> {
    let x = f32::from(sector_x) * 32.0 + local_x;
    let y = f32::from(sector_y) * 32.0 + local_y;
    let z = world_z;
    (x.is_finite()
        && y.is_finite()
        && z.is_finite()
        && x.abs() < 100_000.0
        && y.abs() < 100_000.0
        && z.abs() < 20_000.0)
        .then_some([x, y, z])
}

/// Reads world coordinates directly from a validated `CEntity` pointer on 1.0.2.1
/// with zero locks and zero script native calls.
unsafe fn read_entity_world_coords(entity: u64) -> Option<[f32; 3]> {
    if !ptr_ok(entity) {
        return None;
    }
    // SAFETY: validated `CEntity` pointer; `[+0x70..+0x80]` holds `(local_x, local_y, z, sector_x, sector_y)`.
    unsafe {
        let local_x = ((entity + 0x70) as *const f32).read_unaligned();
        let local_y = ((entity + 0x74) as *const f32).read_unaligned();
        let world_z = ((entity + 0x78) as *const f32).read_unaligned();
        let sector_x = ((entity + 0x7C) as *const i16).read_unaligned();
        let sector_y = ((entity + 0x7E) as *const i16).read_unaligned();
        decode_sector_world_coords(local_x, local_y, world_z, sector_x, sector_y)
    }
}

fn parse_game_clock(dt: GameDateTime) -> Option<(u8, u8)> {
    (dt.year >= 1970
        && (0..=11).contains(&dt.month)
        && (1..=31).contains(&dt.day)
        && (0..=23).contains(&dt.hour)
        && (0..=59).contains(&dt.minute))
    .then_some((dt.hour as u8, dt.minute as u8))
}

unsafe fn sample_world_ambient(ctx: &HookContext) -> WorldAmbientInfo {
    let Some(clock_rva) = ctx.weather_clock_rva else {
        return WorldAmbientInfo::default();
    };
    // SAFETY: verified retail 1.0.2.1 clock global (`0x0AB5_CDC0`) and weather table on title thread.
    let dt = unsafe { ((ctx.base + clock_rva) as *const GameDateTime).read_unaligned() };
    let clock_hm = parse_game_clock(dt);
    let weather_en = unsafe { crate::rain::current_weather_name(ctx.base) };
    WorldAmbientInfo { clock_hm, weather_en }
}

/// Samples live title state on the main title thread.
///
/// # Safety
/// Must be called ONLY from `update_presence_hook` on the main title thread,
/// with valid `gs:[0x58]` static TLS and no title locks held on entry.
unsafe fn sample_title_state(ctx: &HookContext) -> SampledTitleState {
    // 1. Copy built-in Rich Presence singleton under `presence_lock`, then unlock immediately.
    let presence_init = unsafe { ((ctx.base + ctx.spec.presence_init) as *const u8).read() };
    let rp = if presence_init != 0 {
        let (template_hash, count, fields) = {
            let _guard = unsafe { TitleLock::acquire(ctx, ctx.spec.presence_lock) };
            let data = ctx.base + ctx.spec.presence_data;
            let template_hash = unsafe { ((data + RP_OFF_TEMPLATE) as *const u32).read_unaligned() };
            let count = (unsafe { ((data + RP_OFF_COUNT) as *const u32).read_unaligned() } as usize)
                .min(RP_MAX_FIELDS);
            let mut fields = [(0u32, 0u32); RP_MAX_FIELDS];
            for (i, slot) in fields.iter_mut().take(count).enumerate() {
                let entry = data + RP_OFF_FIELDS + i * 8;
                let fh = unsafe { (entry as *const u32).read_unaligned() };
                let vh = unsafe { ((entry + 4) as *const u32).read_unaligned() };
                *slot = (fh, vh);
            }
            (template_hash, count, fields)
        };
        decode_rich_presence(template_hash, &fields[..count])
    } else {
        RichPresenceInfo::default()
    };

    // 2. Read pause / frontend / mission flags and validate `LOCAL_PLAYER`.
    let ui_frontend = unsafe { ((ctx.base + ctx.spec.ui_frontend_active) as *const u8).read() } != 0;
    let paused = unsafe {
        ((ctx.base + ctx.spec.user_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.menu_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.sys_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.extra_pause) as *const u8).read() != 0
    };
    let on_mission = unsafe { ((ctx.base + ctx.spec.on_mission_flag) as *const u8).read() } != 0;
    let random_event = unsafe { ((ctx.base + ctx.spec.random_event_flag) as *const u8).read() } != 0;
    let local_player = unsafe { ((ctx.base + ctx.spec.local_player) as *const u64).read_unaligned() };
    let player_valid = ptr_ok(local_player)
        && unsafe { ((local_player + 0x30) as *const u8).read() } == ENTITY_TYPE_PED;

    let mode = if !player_valid {
        if ui_frontend || rp.is_menu_template {
            GameMode::MainMenu
        } else if presence_init != 0 {
            GameMode::Loading
        } else {
            GameMode::Starting
        }
    } else if paused || ui_frontend {
        GameMode::Paused
    } else {
        GameMode::InWorld
    };

    let chapter = if let Some(ch) = rp.chapter {
        LAST_CHAPTER.store(ch, Ordering::Relaxed);
        Some(ch)
    } else if matches!(mode, GameMode::Starting | GameMode::MainMenu) {
        LAST_CHAPTER.store(0, Ordering::Relaxed);
        None
    } else {
        let cached = LAST_CHAPTER.load(Ordering::Relaxed);
        (1..=5).contains(&cached).then_some(cached)
    };

    if !player_valid {
        return SampledTitleState {
            snapshot: PresenceSnapshot {
                mode,
                chapter,
                character: rp.character,
                ..Default::default()
            },
            ambient: WorldAmbientInfo::default(),
            coords: None,
        };
    }

    // 3. PED ECS reads + world coords + live clock/weather (zero title locks needed).
    let ped_handle = unsafe { ((local_player + 0x9C) as *const u32).read_unaligned() };
    let character = unsafe { read_character(ctx, local_player, ped_handle, rp.character) };
    let wanted_level = unsafe { read_wanted_level(ctx, ped_handle) };
    let travel = Some(unsafe { read_travel_mode(ctx, ped_handle) });
    let coords = unsafe { read_entity_world_coords(local_player) };
    let ambient = unsafe { sample_world_ambient(ctx) };

    // 4. Cached player zone hashes under `zone_lock`, unlocked BEFORE `TheText::Get`.
    let mut zone_hashes = [0u32; 7];
    {
        type GetZoneFn = unsafe extern "system" fn(*mut ZoneInfo, u32) -> bool;
        let get_zone: GetZoneFn = unsafe { std::mem::transmute(ctx.base + ctx.spec.get_local_player_zone) };
        let _zone_guard = unsafe { TitleLock::acquire(ctx, ctx.spec.zone_lock) };
        for level in 1u32..=6 {
            let mut info = ZoneInfo::default();
            if unsafe { get_zone(&raw mut info, level) } && info.label_hash != 0 {
                zone_hashes[level as usize] = info.label_hash;
            }
        }
    }

    // 5. Resolve localized zone strings & active mission title via `TheText::Get` (no other locks held).
    type TheTextGetFn = unsafe extern "system" fn(u32, bool) -> *const u8;
    let text_get: TheTextGetFn = unsafe { std::mem::transmute(ctx.base + ctx.spec.the_text_get) };
    let mut zone_labels: [Option<String>; 7] = Default::default();
    for level in 1usize..=6 {
        let hash = zone_hashes[level];
        if hash == 0 {
            continue;
        }
        if let Some(prev) = (1..level).find(|&p| zone_hashes[p] == hash) {
            zone_labels[level] = zone_labels[prev].clone();
            continue;
        }
        let ptr = unsafe { text_get(hash, false) };
        zone_labels[level] = unsafe { read_bounded_cstr(ptr, MAX_GXT_STRING_BYTES) };
    }
    let (district, region) = pick_district_and_region(&zone_hashes, &zone_labels);

    let mission = if on_mission {
        let telemetry_ctx_ptr =
            unsafe { ((ctx.base + ctx.spec.telemetry_ctx) as *const u64).read_unaligned() };
        let mission_table_ptr =
            unsafe { ((ctx.base + ctx.spec.mission_metadata_table) as *const u64).read_unaligned() };
        unsafe { resolve_active_mission(true, telemetry_ctx_ptr, mission_table_ptr, text_get) }
    } else {
        None
    };

    SampledTitleState {
        snapshot: PresenceSnapshot {
            mode,
            district,
            region,
            mission,
            chapter,
            on_mission,
            random_event,
            activity: rp.activity,
            character,
            wanted_level,
            travel,
            raw_presence: None,
        },
        ambient,
        coords,
    }
}

/// Replacement for `CNetworkPresence::Update` (`title+0x220_A1F0`) on the main title thread.
extern "system" fn update_presence_hook() {
    let Some(ctx) = HOOK_CTX.get() else {
        return;
    };
    // Instant (~2ns) gameplay-vs-pause check so Clean HUD immediately reveals the
    // title's UI plane whenever the Pause Menu, Map, or Main Menu opens.
    // SAFETY: static `.data` byte flags on retail build 1.0.2.1.
    let gameplay_active = unsafe {
        let ui_frontend = ((ctx.base + ctx.spec.ui_frontend_active) as *const u8).read() != 0;
        let paused = ((ctx.base + ctx.spec.user_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.menu_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.sys_pause) as *const u8).read() != 0
            || ((ctx.base + ctx.spec.extra_pause) as *const u8).read() != 0;
        let local_player = ((ctx.base + ctx.spec.local_player) as *const u64).read_unaligned();
        let player_valid = ptr_ok(local_player)
            && ((local_player + 0x30) as *const u8).read() == ENTITY_TYPE_PED;
        player_valid && !paused && !ui_frontend
    };
    if LAST_CLEAN_HUD_GAMEPLAY.swap(gameplay_active, Ordering::Relaxed) != gameplay_active {
        larp_gpu::overlay::set_clean_hud_gameplay_active(gameplay_active);
    }

    let now_ms = SAMPLE_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1;
    let prev = LAST_SAMPLE_MS.load(Ordering::Relaxed);
    if prev != 0 && now_ms.saturating_sub(prev) < SAMPLE_INTERVAL_MS {
        return;
    }
    if LAST_SAMPLE_MS
        .compare_exchange(prev, now_ms, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: invoked on the main title thread in place of `CNetworkPresence::Update`.
        let sampled = unsafe { sample_title_state(ctx) };
        if matches!(sampled.snapshot.mode, GameMode::InWorld | GameMode::Paused) {
            let loc_name = sampled
                .snapshot
                .district
                .as_deref()
                .or(sampled.snapshot.region.as_deref())
                .unwrap_or("");
            larp_gpu::overlay::set_live_location(loc_name, sampled.coords);
            larp_hle::set_current_photo_district(loc_name);
        } else {
            larp_gpu::overlay::set_live_location("", None);
            larp_hle::set_current_photo_district("");
        }
        update_with_ambient(sampled.snapshot, sampled.ambient);
    });
}

enum ConnectOutcome {
    Connected(pipe::PipeHandle, String),
    RejectedAppId(Option<String>),
    Unavailable,
}

fn try_connect(rt: &RpcRuntime, cfg: &WorkerConfig) -> ConnectOutcome {
    let handshake = encode_handshake(&cfg.app_id);
    for pipe_name in &cfg.pipe_names {
        if rt.is_shutting_down() {
            return ConnectOutcome::Unavailable;
        }
        let Ok(conn) = pipe::PipeHandle::connect(pipe_name) else {
            continue;
        };
        if conn.write_frame(Opcode::Handshake, handshake.as_bytes()).is_err() {
            continue;
        }
        let deadline = Instant::now() + cfg.handshake_timeout;
        loop {
            if rt.is_shutting_down() {
                return ConnectOutcome::Unavailable;
            }
            match conn.try_read_frame(|| rt.is_shutting_down()) {
                Ok(Some((op, payload))) => match parse_ipc_reply(op, &payload) {
                    IpcReply::Ready => {
                        return ConnectOutcome::Connected(conn, pipe_name.clone());
                    }
                    IpcReply::Close { code: Some(4000), message } => {
                        return ConnectOutcome::RejectedAppId(message);
                    }
                    IpcReply::Ping(data) => {
                        if conn.write_frame(Opcode::Pong, &data).is_err() {
                            break;
                        }
                    }
                    IpcReply::Close { .. } | IpcReply::Error { .. } => break,
                    _ => {}
                },
                Ok(None) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    }
    ConnectOutcome::Unavailable
}

fn format_coop_badge(coop: &crate::coop::CoopPresence, locale: PresenceLocale) -> String {
    use crate::coop::CoopPresenceMode;
    match (coop.mode, locale) {
        (CoopPresenceMode::Host, PresenceLocale::En) => {
            format!("Co-op Host ({}/{})", coop.player_count, coop.max_players)
        }
        (CoopPresenceMode::Host, PresenceLocale::De) => {
            format!("Koop-Host ({}/{})", coop.player_count, coop.max_players)
        }
        (CoopPresenceMode::Join, PresenceLocale::En) if coop.connected => {
            format!("Co-op ({}/{})", coop.player_count, coop.max_players)
        }
        (CoopPresenceMode::Join, PresenceLocale::De) if coop.connected => {
            format!("Koop ({}/{})", coop.player_count, coop.max_players)
        }
        (CoopPresenceMode::Join, PresenceLocale::En) => "Co-op Connecting".to_owned(),
        (CoopPresenceMode::Join, PresenceLocale::De) => "Koop verbindet".to_owned(),
        (CoopPresenceMode::Loopback, PresenceLocale::En) => "Co-op Loopback".to_owned(),
        (CoopPresenceMode::Loopback, PresenceLocale::De) => "Koop-Loopback".to_owned(),
    }
}

fn time_of_day_period(hour: u8, locale: PresenceLocale) -> &'static str {
    match (hour, locale) {
        (5..=11, PresenceLocale::En) => "Morning",
        (12..=16, PresenceLocale::En) => "Afternoon",
        (17..=20, PresenceLocale::En) => "Evening",
        (_, PresenceLocale::En) => "Night",
        (5..=11, PresenceLocale::De) => "Morgen",
        (12..=16, PresenceLocale::De) => "Nachmittag",
        (17..=20, PresenceLocale::De) => "Abend",
        (_, PresenceLocale::De) => "Nacht",
    }
}

fn localize_weather_name(weather_en: &str, locale: PresenceLocale) -> &str {
    if locale == PresenceLocale::En {
        return weather_en;
    }
    match weather_en {
        "Extra sunny" => "Sehr sonnig",
        "Sunny" => "Sonnig",
        "Clear" => "Klar",
        "Clearing" => "Aufklarend",
        "Fair" => "Heiter",
        "Pastel sky" => "Pastellhimmel",
        "Partly cloudy" => "Teils bewölkt",
        "Scattered clouds" => "Aufgelockert",
        "Clouds" | "Cloudy" => "Bewölkt",
        "Light overcast" => "Leicht bedeckt",
        "Overcast" => "Bedeckt",
        "Dark overcast" => "Stark bedeckt",
        "Fog" | "Foggy" => "Neblig",
        "Mist" | "Misty" => "Dunstig",
        "Haze" => "Diesig",
        "Smog" => "Smog",
        "Windy" | "Wind" => "Windig",
        "Dust" => "Staubig",
        "Sandstorm" => "Sandsturm",
        "Drizzle" => "Nieselregen",
        "Shower" | "Showers" => "Schauer",
        "Rain" => "Regen",
        "Heavy rain" => "Starkregen",
        "Thunder" => "Donner",
        "Storm" => "Sturm",
        "Thunderstorm" | "Thunder & lightning" => "Gewitter",
        "Tropical storm" => "Tropensturm",
        "Hurricane" => "Hurrikan",
        "Hail" => "Hagel",
        "Frost" => "Frost",
        "Cold" => "Kalt",
        "Light snow" => "Leichter Schnee",
        "Snow" | "Christmas snow" => "Schnee",
        "Heavy snow" => "Starker Schnee",
        "Blizzard" => "Schneesturm",
        "Heat wave" => "Hitzewelle",
        "Hot" => "Heiß",
        other => other,
    }
}

fn format_ambient_suffix(ambient: &WorldAmbientInfo, locale: PresenceLocale) -> Option<String> {
    let mut parts: Vec<String> = Vec::with_capacity(2);
    if let Some(w) = ambient.weather_en
        && !w.trim().is_empty()
    {
        parts.push(localize_weather_name(w.trim(), locale).to_owned());
    }
    if let Some((h, m)) = ambient.clock_hm
        && h < 24
        && m < 60
    {
        parts.push(format!("{} {:02}:{:02}", time_of_day_period(h, locale), h, m));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn format_activity_v2(
    snapshot: &PresenceSnapshot,
    coop: Option<&crate::coop::CoopPresence>,
    ambient: &WorldAmbientInfo,
    start_timestamp: u64,
    locale: PresenceLocale,
) -> ActivityPayload {
    let mut activity = format_activity(snapshot, start_timestamp, locale);
    let mut state_parts: Vec<String> = Vec::with_capacity(3);
    if let Some(coop) = coop {
        state_parts.push(format_coop_badge(coop, locale));
    }
    if let Some(existing) = activity.state.take() {
        state_parts.push(existing);
    }
    if matches!(snapshot.mode, GameMode::InWorld | GameMode::Paused)
        && let Some(amb) = format_ambient_suffix(ambient, locale)
    {
        state_parts.push(amb);
    }
    if !state_parts.is_empty() {
        let combined = state_parts.join(" · ");
        activity.state = clamp_discord_field(&combined);
    }
    activity
}

#[cfg(test)]
fn format_activity_with_coop(
    snapshot: &PresenceSnapshot,
    coop: Option<&crate::coop::CoopPresence>,
    start_timestamp: u64,
    locale: PresenceLocale,
) -> ActivityPayload {
    format_activity_v2(
        snapshot,
        coop,
        &WorldAmbientInfo::default(),
        start_timestamp,
        locale,
    )
}

fn run_worker(rt: Arc<RpcRuntime>, cfg: WorkerConfig) {
    let pid = std::process::id();
    let start_ts = unix_now();
    let mut nonce_seq: u64 = 0;
    let mut throttle = PresenceThrottle::new(cfg.min_update_interval);
    let mut conn: Option<(pipe::PipeHandle, String)> = None;
    let mut backoff_idx: usize = 0;
    let mut next_connect_at = Instant::now();
    let mut rejected_app_id = false;
    let mut logged_unavailable = false;
    let mut last_gen: u64 = 0;
    let mut latest_snapshot = PresenceSnapshot::default();
    let mut latest_ambient = WorldAmbientInfo::default();
    let mut last_coop: Option<crate::coop::CoopPresence> = None;

    let mut next_nonce = || {
        nonce_seq = nonce_seq.wrapping_add(1);
        format!("{pid}-{nonce_seq}")
    };

    loop {
        // 1. Pull latest snapshot, ambient weather/time & Co-op session state without holding the lock across pipe I/O.
        let new_update = {
            let state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
            if state.shutdown {
                break;
            }
            if state.generation != last_gen {
                last_gen = state.generation;
                Some((state.latest.clone(), state.ambient.clone()))
            } else {
                None
            }
        };
        let mut dirty = false;
        if let Some((snapshot, ambient)) = new_update {
            latest_snapshot = snapshot;
            latest_ambient = ambient;
            dirty = true;
        }
        let coop_now = crate::coop::presence_summary();
        if coop_now != last_coop {
            last_coop = coop_now;
            dirty = true;
        }
        if dirty {
            let activity = format_activity_v2(
                &latest_snapshot,
                last_coop.as_ref(),
                &latest_ambient,
                start_ts,
                cfg.locale,
            );
            throttle.set_desired(activity);
        }

        // 2. If Discord permanently rejected this Client ID (code 4000), park until shutdown.
        if rejected_app_id {
            let mut state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
            while !state.shutdown {
                state = rt.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            break;
        }

        // 3. Connect / reconnect with exponential backoff when disconnected.
        if conn.is_none() {
            let now = Instant::now();
            if now >= next_connect_at {
                match try_connect(&rt, &cfg) {
                    ConnectOutcome::Connected(handle, pipe_path) => {
                        backoff_idx = 0;
                        logged_unavailable = false;
                        let label = short_pipe_name(&pipe_path);
                        tracing::info!(pipe = label, app_id = %cfg.app_id, "discord: connected");
                        if cfg.log_stdout {
                            println!("discord        connected (pipe {label})");
                        }
                        conn = Some((handle, pipe_path));
                    }
                    ConnectOutcome::RejectedAppId(message) => {
                        let detail = message.as_deref().unwrap_or("Invalid Client ID");
                        tracing::warn!(app_id = %cfg.app_id, detail, "discord: rejected app id (code 4000)");
                        if cfg.log_stdout {
                            println!("discord        rejected app id {} (code 4000: {detail})", cfg.app_id);
                        }
                        rejected_app_id = true;
                        continue;
                    }
                    ConnectOutcome::Unavailable => {
                        let delay = cfg
                            .backoff_schedule
                            .get(backoff_idx)
                            .copied()
                            .unwrap_or(Duration::from_secs(30));
                        backoff_idx = (backoff_idx + 1).min(cfg.backoff_schedule.len().saturating_sub(1));
                        next_connect_at = Instant::now() + delay;
                        if !logged_unavailable {
                            logged_unavailable = true;
                            tracing::info!(?delay, "discord: client not running; will retry in background");
                        } else {
                            tracing::debug!(?delay, "discord: reconnect retry scheduled");
                        }
                    }
                }
            }

            if conn.is_none() {
                let wait_dur = next_connect_at.saturating_duration_since(Instant::now());
                if !wait_dur.is_zero() {
                    let state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
                    if !state.shutdown && state.generation == last_gen {
                        let _ = rt.wake.wait_timeout(state, wait_dur);
                    }
                }
                continue;
            }
        }

        // 4. Connected: drain incoming frames (PING -> PONG, CLOSE, ERROR) non-blockingly.
        let mut disconnect_now = false;
        if let Some((ref handle, _)) = conn {
            loop {
                match handle.try_read_frame(|| rt.is_shutting_down()) {
                    Ok(Some((op, payload))) => match parse_ipc_reply(op, &payload) {
                        IpcReply::Ping(data) => {
                            if handle.write_frame(Opcode::Pong, &data).is_err() {
                                disconnect_now = true;
                                break;
                            }
                        }
                        IpcReply::Close { code: Some(4000), message } => {
                            let detail = message.as_deref().unwrap_or("Invalid Client ID");
                            tracing::warn!(app_id = %cfg.app_id, detail, "discord: rejected app id (code 4000)");
                            if cfg.log_stdout {
                                println!("discord        rejected app id {} (code 4000: {detail})", cfg.app_id);
                            }
                            rejected_app_id = true;
                            disconnect_now = true;
                            break;
                        }
                        IpcReply::Close { code, message } => {
                            tracing::info!(?code, ?message, "discord: IPC closed by client");
                            disconnect_now = true;
                            break;
                        }
                        IpcReply::Error { code, message } => {
                            tracing::warn!(?code, ?message, "discord: RPC error reply");
                        }
                        IpcReply::Ready | IpcReply::ActivityAck | IpcReply::Pong(_) | IpcReply::Other => {}
                    },
                    Ok(None) => break,
                    Err(error) => {
                        tracing::debug!(%error, "discord: pipe read error; reconnecting");
                        disconnect_now = true;
                        break;
                    }
                }
            }
        }

        if disconnect_now {
            conn = None;
            throttle.on_disconnected();
            let delay = cfg
                .backoff_schedule
                .first()
                .copied()
                .unwrap_or(Duration::from_secs(2));
            backoff_idx = 1.min(cfg.backoff_schedule.len().saturating_sub(1));
            next_connect_at = Instant::now() + delay;
            continue;
        }

        // 5. Publish due activity update (deduplicated & rate-limited).
        let now = Instant::now();
        if let Some(activity) = throttle.poll_due(now)
            && let Some((ref handle, _)) = conn
        {
            let nonce = next_nonce();
            let json = encode_set_activity(pid, Some(&activity), &nonce);
            if let Err(error) = handle.write_frame(Opcode::Frame, json.as_bytes()) {
                tracing::debug!(%error, "discord: pipe write failed; reconnecting");
                conn = None;
                throttle.on_disconnected();
                let delay = cfg
                    .backoff_schedule
                    .first()
                    .copied()
                    .unwrap_or(Duration::from_secs(2));
                backoff_idx = 1.min(cfg.backoff_schedule.len().saturating_sub(1));
                next_connect_at = Instant::now() + delay;
                continue;
            }
        }

        // 6. Wait for next update, shutdown, rate-limit flush, or periodic ping/disconnect poll.
        let wait_dur = match throttle.time_until_due(Instant::now()) {
            Some(due) if due < cfg.poll_interval => due,
            _ => cfg.poll_interval,
        };
        let state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !state.shutdown && state.generation == last_gen && !wait_dur.is_zero() {
            let _ = rt.wake.wait_timeout(state, wait_dur);
        }
    }

    // Best-effort clean activity clear + CLOSE frame before releasing the pipe handle.
    if let Some((handle, _)) = conn.take() {
        let nonce = next_nonce();
        let clear = encode_set_activity(pid, None, &nonce);
        let _ = handle.write_frame(Opcode::Frame, clear.as_bytes());
        let _ = handle.write_frame(Opcode::Close, b"{}");
    }

    let mut state = rt.shared.lock().unwrap_or_else(|e| e.into_inner());
    state.finished = true;
    rt.wake.notify_all();
}

#[cfg(windows)]
mod pipe {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;
    use std::thread;
    use std::time::{Duration, Instant};

    use larp_game::discord_rpc::{Opcode, decode_frame_header, encode_frame};

    type Handle = *mut c_void;

    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const ERROR_PIPE_BUSY: i32 = 231;
    const FRAME_BODY_TIMEOUT: Duration = Duration::from_millis(500);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            file_name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security_attributes: *mut c_void,
            creation_disposition: u32,
            flags_and_attributes: u32,
            template_file: Handle,
        ) -> Handle;
        fn WaitNamedPipeW(named_pipe_name: *const u16, timeout_ms: u32) -> i32;
        fn PeekNamedPipe(
            named_pipe: Handle,
            buffer: *mut c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            total_bytes_avail: *mut u32,
            bytes_left_this_message: *mut u32,
        ) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut c_void,
            number_of_bytes_to_read: u32,
            number_of_bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            file: Handle,
            buffer: *const c_void,
            number_of_bytes_to_write: u32,
            number_of_bytes_written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(object: Handle) -> i32;
    }

    pub(super) struct PipeHandle(Handle);

    // SAFETY: Win32 pipe handles are process-wide kernel handles; only one worker thread owns it.
    unsafe impl Send for PipeHandle {}

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: owned kernel handle opened by `CreateFileW`.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl PipeHandle {
        pub(super) fn connect(path: &str) -> io::Result<Self> {
            let wide = to_wide_nul(path);
            let open = || {
                // SAFETY: `wide` is NUL-terminated UTF-16 and all flags are documented Win32 constants.
                unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        ptr::null_mut(),
                        OPEN_EXISTING,
                        0,
                        ptr::null_mut(),
                    )
                }
            };

            let mut handle = open();
            if handle == INVALID_HANDLE_VALUE {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_PIPE_BUSY) {
                    // SAFETY: `wide` is NUL-terminated UTF-16.
                    if unsafe { WaitNamedPipeW(wide.as_ptr(), 50) } != 0 {
                        handle = open();
                    }
                }
                if handle == INVALID_HANDLE_VALUE {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(Self(handle))
        }

        pub(super) fn available(&self) -> io::Result<u32> {
            let mut avail: u32 = 0;
            // SAFETY: valid owned pipe handle and valid out pointer.
            let ok = unsafe {
                PeekNamedPipe(
                    self.0,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &raw mut avail,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(avail)
            }
        }

        fn write_all(&self, mut buf: &[u8]) -> io::Result<()> {
            while !buf.is_empty() {
                let chunk = buf.len().min(u32::MAX as usize) as u32;
                let mut written: u32 = 0;
                // SAFETY: `buf` is valid for `chunk` readable bytes and `written` is a valid out pointer.
                let ok = unsafe {
                    WriteFile(
                        self.0,
                        buf.as_ptr().cast(),
                        chunk,
                        &raw mut written,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if written == 0 {
                    return Err(io::Error::new(io::ErrorKind::WriteZero, "pipe write returned 0"));
                }
                buf = &buf[written as usize..];
            }
            Ok(())
        }

        fn read_exact_bounded(
            &self,
            buf: &mut [u8],
            should_stop: impl Fn() -> bool,
        ) -> io::Result<()> {
            let mut read_total = 0usize;
            let deadline = Instant::now() + FRAME_BODY_TIMEOUT;
            while read_total < buf.len() {
                let avail = self.available()? as usize;
                if avail == 0 {
                    if should_stop() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "shutdown"));
                    }
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "incomplete IPC frame"));
                    }
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let want = (buf.len() - read_total).min(avail).min(u32::MAX as usize) as u32;
                let mut got: u32 = 0;
                // SAFETY: slice has `want` writable bytes and `PeekNamedPipe` confirmed data is buffered.
                let ok = unsafe {
                    ReadFile(
                        self.0,
                        buf[read_total..].as_mut_ptr().cast(),
                        want,
                        &raw mut got,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if got == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "pipe EOF"));
                }
                read_total += got as usize;
            }
            Ok(())
        }

        pub(super) fn write_frame(&self, op: Opcode, payload: &[u8]) -> io::Result<()> {
            let frame = encode_frame(op, payload)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            self.write_all(&frame)
        }

        pub(super) fn try_read_frame(
            &self,
            should_stop: impl Fn() -> bool,
        ) -> io::Result<Option<(Opcode, Vec<u8>)>> {
            let avail = self.available()?;
            if avail < 8 {
                return Ok(None);
            }
            let mut header = [0u8; 8];
            self.read_exact_bounded(&mut header, &should_stop)?;
            let (op, len) = decode_frame_header(header)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut payload = vec![0u8; len];
            if len > 0 {
                self.read_exact_bounded(&mut payload, &should_stop)?;
            }
            Ok(Some((op, payload)))
        }
    }
}

#[cfg(not(windows))]
mod pipe {
    use std::io;
    use larp_game::discord_rpc::Opcode;

    pub(super) struct PipeHandle;

    impl PipeHandle {
        pub(super) fn connect(_path: &str) -> io::Result<Self> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "Windows named pipes only"))
        }

        pub(super) fn write_frame(&self, _op: Opcode, _payload: &[u8]) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "Windows named pipes only"))
        }

        pub(super) fn try_read_frame(
            &self,
            _should_stop: impl Fn() -> bool,
        ) -> io::Result<Option<(Opcode, Vec<u8>)>> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "Windows named pipes only"))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::io;
    use std::ptr;
    use std::sync::atomic::AtomicU64;

    use larp_game::discord_rpc::{
        Character, DEFAULT_DISCORD_APP_ID, GameMode, TravelMode, decode_frame_header, encode_frame,
    };

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const ERROR_PIPE_CONNECTED: i32 = 535;
    const TEST_BACKOFF: &[Duration] = &[
        Duration::from_millis(25),
        Duration::from_millis(50),
        Duration::from_millis(100),
    ];

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer_size: u32,
            in_buffer_size: u32,
            default_timeout: u32,
            security_attributes: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(named_pipe: Handle, overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(named_pipe: Handle) -> i32;
        fn FlushFileBuffers(file: Handle) -> i32;
        fn PeekNamedPipe(
            named_pipe: Handle,
            buffer: *mut c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            total_bytes_avail: *mut u32,
            bytes_left_this_message: *mut u32,
        ) -> i32;
        fn ReadFile(
            file: Handle,
            buffer: *mut c_void,
            number_of_bytes_to_read: u32,
            number_of_bytes_read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            file: Handle,
            buffer: *const c_void,
            number_of_bytes_to_write: u32,
            number_of_bytes_written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(object: Handle) -> i32;
    }

    struct MockPipeServer(Handle);
    unsafe impl Send for MockPipeServer {}

    impl Drop for MockPipeServer {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    impl MockPipeServer {
        fn flush(&self) {
            unsafe {
                FlushFileBuffers(self.0);
            }
        }

        #[allow(dead_code)]
        fn force_disconnect(&self) {
            unsafe {
                DisconnectNamedPipe(self.0);
            }
        }
        fn create(name: &str) -> io::Result<Self> {
            let wide = pipe::to_wide_nul(name);
            let h = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    4,
                    64 * 1024,
                    64 * 1024,
                    0,
                    ptr::null_mut(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(h))
        }

        fn accept(&self) -> io::Result<()> {
            let ok = unsafe { ConnectNamedPipe(self.0, ptr::null_mut()) };
            if ok != 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_PIPE_CONNECTED) {
                Ok(())
            } else {
                Err(err)
            }
        }

        fn read_exact_timeout(&self, buf: &mut [u8], timeout: Duration) -> io::Result<()> {
            let deadline = Instant::now() + timeout;
            let mut got_total = 0usize;
            while got_total < buf.len() {
                let mut avail: u32 = 0;
                let ok = unsafe {
                    PeekNamedPipe(
                        self.0,
                        ptr::null_mut(),
                        0,
                        ptr::null_mut(),
                        &raw mut avail,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if avail == 0 {
                    if Instant::now() >= deadline {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "server read timeout"));
                    }
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let want = (buf.len() - got_total).min(avail as usize) as u32;
                let mut read: u32 = 0;
                let ok = unsafe {
                    ReadFile(
                        self.0,
                        buf[got_total..].as_mut_ptr().cast(),
                        want,
                        &raw mut read,
                        ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(io::Error::last_os_error());
                }
                if read == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
                }
                got_total += read as usize;
            }
            Ok(())
        }

        fn read_frame(&self, timeout: Duration) -> io::Result<(Opcode, Vec<u8>)> {
            let mut hdr = [0u8; 8];
            self.read_exact_timeout(&mut hdr, timeout)?;
            let (op, len) = decode_frame_header(hdr)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let mut body = vec![0u8; len];
            if len > 0 {
                self.read_exact_timeout(&mut body, timeout)?;
            }
            Ok((op, body))
        }

        fn write_frame(&self, op: Opcode, payload: &[u8]) -> io::Result<()> {
            let frame = encode_frame(op, payload).unwrap();
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.0,
                    frame.as_ptr().cast(),
                    frame.len() as u32,
                    &raw mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || written as usize != frame.len() {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    fn unique_pipe_name(tag: &str) -> String {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\absinth-discord-rpc-test-{tag}-{}-{id}", std::process::id())
    }

    fn test_config(pipe_name: String) -> WorkerConfig {
        WorkerConfig {
            app_id: DEFAULT_DISCORD_APP_ID.to_owned(),
            locale: PresenceLocale::En,
            pipe_names: vec![pipe_name],
            min_update_interval: Duration::from_millis(25),
            backoff_schedule: TEST_BACKOFF,
            handshake_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_millis(15),
            log_stdout: false,
        }
    }

    const READY_JSON: &[u8] = br#"{"cmd":"DISPATCH","data":{"v":1},"evt":"READY","nonce":null}"#;

    #[test]
    fn live_named_pipe_handshake_activity_ping_pong_and_clean_shutdown() {
        let pipe_name = unique_pipe_name("full");
        let server = MockPipeServer::create(&pipe_name).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();

        let srv_thread = thread::spawn(move || {
            server.accept().unwrap();

            // 1. Handshake -> READY
            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Handshake);
            let hs = String::from_utf8(body).unwrap();
            assert!(hs.contains(DEFAULT_DISCORD_APP_ID), "{hs}");
            server.write_frame(Opcode::Frame, READY_JSON).unwrap();

            // 2. Initial SET_ACTIVITY (Starting up)
            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let initial = String::from_utf8(body).unwrap();
            assert!(initial.contains(r#""cmd":"SET_ACTIVITY""#), "{initial}");
            assert!(initial.contains(r#""details":"Starting up""#), "{initial}");
            tx.send("initial_ok").unwrap();

            // 3. Updated SET_ACTIVITY after `update()`
            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let updated = String::from_utf8(body).unwrap();
            assert!(updated.contains(r#""details":"Mission: Gone Fishing""#), "{updated}");
            assert!(updated.contains(r#""state":"Ocean Beach, Vice City · Jason""#), "{updated}");

            // 4. Server PING -> Client PONG with identical payload
            server.write_frame(Opcode::Ping, b"hb-ping-42").unwrap();
            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Pong);
            assert_eq!(body, b"hb-ping-42");
            tx.send("pong_ok").unwrap();

            // 5. Shutdown sends clear SET_ACTIVITY (activity: null) + CLOSE
            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let cleared = String::from_utf8(body).unwrap();
            assert!(cleared.contains(r#""activity":null"#), "{cleared}");

            let (op, _body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Close);
        });

        let rt = RpcRuntime::start(test_config(pipe_name));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "initial_ok");

        rt.update(PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("Ocean Beach".into()),
            region: Some("Vice City".into()),
            mission: Some("Gone Fishing".into()),
            character: Some(Character::Jason),
            wanted_level: 0,
            travel: Some(TravelMode::Driving),
            ..Default::default()
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "pong_ok");

        let t0 = Instant::now();
        rt.shutdown_bounded(Duration::from_millis(500));
        assert!(t0.elapsed() < Duration::from_millis(500));
        srv_thread.join().unwrap();
    }

    #[test]
    fn live_named_pipe_close_4000_stops_retrying() {
        let pipe_name = unique_pipe_name("close4000");
        let server1 = MockPipeServer::create(&pipe_name).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pipe_name_clone = pipe_name.clone();

        let srv_thread = thread::spawn(move || {
            server1.accept().unwrap();
            let (op, _) = server1.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Handshake);
            server1
                .write_frame(Opcode::Close, br#"{"code":4000,"message":"Invalid Client ID"}"#)
                .unwrap();
            server1.flush();
            drop(server1);
            tx.send("rejected").unwrap();

            // Ensure worker does NOT reconnect even if a fresh pipe opens while backoff is 25ms.
            let server2 = MockPipeServer::create(&pipe_name_clone).unwrap();
            let second_connected = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&second_connected);
            let watcher = thread::spawn(move || {
                if server2.accept().is_ok() {
                    flag.store(true, Ordering::Release);
                }
            });
            thread::sleep(Duration::from_millis(180));
            assert!(
                !second_connected.load(Ordering::Acquire),
                "worker must not retry after CLOSE 4000"
            );
            // Unblock `server2.accept()` so the test thread exits cleanly.
            let _ = pipe::PipeHandle::connect(&pipe_name_clone);
            let _ = watcher.join();
        });

        let rt = RpcRuntime::start(test_config(pipe_name));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "rejected");
        srv_thread.join().unwrap();
        rt.shutdown_bounded(Duration::from_millis(300));
    }

    #[test]
    fn live_named_pipe_delayed_server_start_connects_on_retry() {
        let pipe_name = unique_pipe_name("delayed");
        let rt = RpcRuntime::start(test_config(pipe_name.clone()));

        // Let the first connect attempt miss so the worker enters backoff.
        thread::sleep(Duration::from_millis(70));
        let server = MockPipeServer::create(&pipe_name).unwrap();

        let srv_thread = thread::spawn(move || {
            server.accept().unwrap();
            let (op, _) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Handshake);
            server.write_frame(Opcode::Frame, READY_JSON).unwrap();

            let (op, body) = server.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let msg = String::from_utf8(body).unwrap();
            assert!(msg.contains(r#""details":"Starting up""#), "{msg}");
        });

        srv_thread.join().unwrap();
        rt.shutdown_bounded(Duration::from_millis(300));
    }

    #[test]
    fn live_named_pipe_disconnect_reconnects_and_resends_latest_state() {
        let pipe_name = unique_pipe_name("reconnect");
        let server1 = MockPipeServer::create(&pipe_name).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let pipe_name_srv = pipe_name.clone();

        let srv_thread = thread::spawn(move || {
            server1.accept().unwrap();
            let (op, _) = server1.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Handshake);
            server1.write_frame(Opcode::Frame, READY_JSON).unwrap();
            let (op, body) = server1.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let first = String::from_utf8(body).unwrap();
            let start_pos = first.find(r#""timestamps":{"start":"#).expect("start timestamp");
            let first_ts = first[start_pos..].split('}').next().unwrap().to_owned();

            // Simulate Discord restarting by dropping pipe #1 and creating pipe #2.
            drop(server1);
            tx.send("dropped").unwrap();

            thread::sleep(Duration::from_millis(60));
            let server2 = MockPipeServer::create(&pipe_name_srv).unwrap();
            server2.accept().unwrap();
            let (op, _) = server2.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Handshake);
            server2.write_frame(Opcode::Frame, READY_JSON).unwrap();

            let (op, body) = server2.read_frame(Duration::from_secs(2)).unwrap();
            assert_eq!(op, Opcode::Frame);
            let resent = String::from_utf8(body).unwrap();
            assert!(resent.contains(r#""state":"Starfish Island""#), "{resent}");
            assert!(resent.contains(&first_ts), "session start timestamp must persist across reconnect: {resent}");
        });

        let rt = RpcRuntime::start(test_config(pipe_name));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "dropped");
        rt.update(PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("Starfish Island".into()),
            ..Default::default()
        });
        srv_thread.join().unwrap();
        rt.shutdown_bounded(Duration::from_millis(300));
    }

    #[test]
    fn rich_presence_hash_decoder_maps_templates_characters_chapters_and_activities() {
        let menu = decode_rich_presence(TEMPLATE_MENU, &[]);
        assert!(menu.is_menu_template);
        assert_eq!(menu.character, None);

        let act = decode_rich_presence(
            TEMPLATE_ACTIVITY,
            &[
                (FIELD_PED, VAL_PR_JASON_AND_LUCIA),
                (FIELD_CHAPTER, VAL_PR_CHAPTER3),
                (FIELD_ACTIVITY, VAL_PR_RACING),
            ],
        );
        assert!(!act.is_menu_template);
        assert_eq!(act.character, Some(Character::JasonAndLucia));
        assert_eq!(act.chapter, Some(3));
        assert_eq!(act.activity, Some(ActivityKind::Racing));

        // Activity field is ignored outside `PRESENCE_ACTIVITY`.
        let ambient = decode_rich_presence(0x547C_25E9, &[(FIELD_ACTIVITY, VAL_PR_SHOPPING)]);
        assert_eq!(ambient.activity, None);
    }

    #[test]
    fn zone_picker_handles_generic_level5_fallback_dedup_and_sparse_promotion() {
        let hashes = [0, 1, 2, 3, 4, 5, 6];
        let labels = [
            None,
            Some("Leonida".into()),
            Some("Leonida".into()),
            Some("Vice-Dale County".into()),
            Some("Vice City".into()),
            Some("Ocean Beach".into()),
            Some("Ocean View Hotel".into()),
        ];
        assert_eq!(
            pick_district_and_region(&hashes, &labels),
            (Some("Ocean Beach".into()), Some("Vice City".into()))
        );

        // Generic level-5 hash falls back to level 6 when available.
        let mut fallback_hashes = hashes;
        fallback_hashes[5] = ZONE_FALLBACK_HASH_A;
        assert_eq!(
            pick_district_and_region(&fallback_hashes, &labels),
            (Some("Ocean View Hotel".into()), Some("Vice City".into()))
        );

        // Sparse area with empty levels 5..=6 promotes level 4 to district and level 3 to region.
        let sparse_labels = [
            None,
            Some("Leonida".into()),
            None,
            Some("Vice-Dale County".into()),
            Some("Grassrivers".into()),
            None,
            None,
        ];
        assert_eq!(
            pick_district_and_region(&hashes, &sparse_labels),
            (Some("Grassrivers".into()), Some("Vice-Dale County".into()))
        );

        // Identical district and region collapse to district only.
        let dup_labels = [
            None,
            Some("Leonida".into()),
            None,
            Some("Vice City".into()),
            Some("Vice City".into()),
            Some("Vice City".into()),
            None,
        ];
        assert_eq!(
            pick_district_and_region(&hashes, &dup_labels),
            (Some("Vice City".into()), Some("Leonida".into()))
        );
    }

    #[test]
    fn bounded_cstr_reader_and_vehicle_travel_classifier_guard_edge_cases() {
        assert_eq!(unsafe { read_bounded_cstr(ptr::null(), 64) }, None);
        assert_eq!(unsafe { read_bounded_cstr(0x100 as *const u8, 64) }, None);

        let ok = b"  Ocean Beach \0ignored";
        assert_eq!(
            unsafe { read_bounded_cstr(ok.as_ptr(), 64) }.as_deref(),
            Some("Ocean Beach")
        );

        let ws = b"   \t\n\0";
        assert_eq!(unsafe { read_bounded_cstr(ws.as_ptr(), 64) }, None);

        let unterminated = [b'A'; 300];
        let bounded = unsafe { read_bounded_cstr(unterminated.as_ptr(), MAX_GXT_STRING_BYTES) }.unwrap();
        assert_eq!(bounded.len(), MAX_GXT_STRING_BYTES);

        assert_eq!(classify_vehicle_travel(Some(0)), TravelMode::Driving);
        assert_eq!(classify_vehicle_travel(Some(1)), TravelMode::Flying);
        assert_eq!(classify_vehicle_travel(Some(5)), TravelMode::Flying);
        assert_eq!(classify_vehicle_travel(Some(6)), TravelMode::Flying);
        assert_eq!(classify_vehicle_travel(Some(9)), TravelMode::Boating);
        assert_eq!(classify_vehicle_travel(Some(10)), TravelMode::Boating);
        assert_eq!(classify_vehicle_travel(Some(11)), TravelMode::Boating);
        assert_eq!(classify_vehicle_travel(None), TravelMode::Driving);
    }

    #[test]
    fn active_mission_resolver_handles_metadata_table_direct_hash_alt_hash_and_off_mission() {
        const HASH_GONE_FISHING: u32 = 0x1111_2222;
        const HASH_DIRECT: u32 = 0x3333_4444;
        const HASH_ALT: u32 = 0x5555_6666;
        const HASH_UNKNOWN: u32 = 0x9999_AAAA;

        unsafe extern "system" fn mock_text_get(hash: u32, return_empty: bool) -> *const u8 {
            assert!(!return_empty);
            match hash {
                HASH_GONE_FISHING => c"Gone Fishing".as_ptr().cast(),
                HASH_DIRECT => c"Breakfast Run".as_ptr().cast(),
                HASH_ALT => c"The Cartel Heist".as_ptr().cast(),
                _ => ptr::null(),
            }
        }

        #[repr(C, align(8))]
        struct Aligned<const N: usize>([u8; N]);

        // Build a synthetic MissionMetadataTable with 2 entries (index 42 -> HASH_GONE_FISHING).
        let mut entry0 = Aligned([0u8; 0x20]);
        entry0.0[0x08..0x0C].copy_from_slice(&7u32.to_ne_bytes());
        entry0.0[0x0C..0x10].copy_from_slice(&HASH_UNKNOWN.to_ne_bytes());

        let mut entry1 = Aligned([0u8; 0x20]);
        entry1.0[0x08..0x0C].copy_from_slice(&(0x1000u32 | 42u32).to_ne_bytes());
        entry1.0[0x0C..0x10].copy_from_slice(&HASH_GONE_FISHING.to_ne_bytes());

        let entries = [entry0.0.as_ptr() as u64, entry1.0.as_ptr() as u64];
        let mut table = Aligned([0u8; 0x48]);
        table.0[0x20..0x28].copy_from_slice(&(entries.as_ptr() as u64).to_ne_bytes());
        table.0[0x28..0x2A].copy_from_slice(&2u16.to_ne_bytes());

        let mut telem = Aligned([0u8; 0x1D8]);
        let set_telem = |buf: &mut Aligned<0x1D8>, raw_id: u64, alt_hash: u32| {
            buf.0[0x190..0x198].copy_from_slice(&raw_id.to_ne_bytes());
            buf.0[0x1C0..0x1C4].copy_from_slice(&alt_hash.to_ne_bytes());
        };

        // 1. Gated off when `on_mission == false`, even with non-zero stale hashes.
        set_telem(&mut telem, 42, HASH_ALT);
        assert_eq!(
            unsafe {
                resolve_active_mission(false, telem.0.as_ptr() as u64, table.0.as_ptr() as u64, mock_text_get)
            },
            None
        );

        // 2. Mission ID 1..=1023 resolves via MissionMetadataTable -> TheText::Get.
        assert_eq!(
            unsafe {
                resolve_active_mission(true, telem.0.as_ptr() as u64, table.0.as_ptr() as u64, mock_text_get)
            }
            .as_deref(),
            Some("Gone Fishing")
        );

        // 3. Direct non-index hash at ctx+0x190 resolves via TheText::Get.
        set_telem(&mut telem, u64::from(HASH_DIRECT), HASH_ALT);
        assert_eq!(
            unsafe {
                resolve_active_mission(true, telem.0.as_ptr() as u64, table.0.as_ptr() as u64, mock_text_get)
            }
            .as_deref(),
            Some("Breakfast Run")
        );

        // 4. Unknown raw_id falls back to alt_hash at ctx+0x1C0 while on mission.
        set_telem(&mut telem, u64::from(HASH_UNKNOWN), HASH_ALT);
        assert_eq!(
            unsafe {
                resolve_active_mission(true, telem.0.as_ptr() as u64, table.0.as_ptr() as u64, mock_text_get)
            }
            .as_deref(),
            Some("The Cartel Heist")
        );

        // 5. Unknown hashes and null pointers return None cleanly.
        set_telem(&mut telem, u64::from(HASH_UNKNOWN), HASH_UNKNOWN);
        assert_eq!(
            unsafe {
                resolve_active_mission(true, telem.0.as_ptr() as u64, table.0.as_ptr() as u64, mock_text_get)
            },
            None
        );
        assert_eq!(unsafe { resolve_active_mission(true, 0, 0, mock_text_get) }, None);
    }

    #[test]
    fn coop_presence_enriches_discord_state_across_modes_and_locales() {
        use crate::coop::{CoopPresence, CoopPresenceMode};
        use larp_game::discord_rpc::MAX_FIELD_CHARS;

        let in_world = PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("Ocean Beach".into()),
            region: Some("Vice City".into()),
            character: Some(Character::Jason),
            travel: Some(TravelMode::Driving),
            ..Default::default()
        };

        // Solo (Co-op inactive) must match base formatter byte-for-byte.
        assert_eq!(
            format_activity_with_coop(&in_world, None, 100, PresenceLocale::En),
            format_activity(&in_world, 100, PresenceLocale::En)
        );

        let host = CoopPresence {
            mode: CoopPresenceMode::Host,
            connected: true,
            player_count: 2,
            max_players: 8,
        };
        let host_en = format_activity_with_coop(&in_world, Some(&host), 100, PresenceLocale::En);
        assert_eq!(host_en.details.as_deref(), Some("Jason · Driving"));
        assert_eq!(host_en.state.as_deref(), Some("Co-op Host (2/8) · Ocean Beach, Vice City"));
        let host_de = format_activity_with_coop(&in_world, Some(&host), 100, PresenceLocale::De);
        assert_eq!(host_de.state.as_deref(), Some("Koop-Host (2/8) · Ocean Beach, Vice City"));

        let join = CoopPresence {
            mode: CoopPresenceMode::Join,
            connected: true,
            player_count: 3,
            max_players: 8,
        };
        let join_en = format_activity_with_coop(&in_world, Some(&join), 100, PresenceLocale::En);
        assert_eq!(join_en.state.as_deref(), Some("Co-op (3/8) · Ocean Beach, Vice City"));

        let join_connecting = CoopPresence { connected: false, player_count: 1, ..join };
        let menu = PresenceSnapshot { mode: GameMode::MainMenu, ..Default::default() };
        let conn_en = format_activity_with_coop(&menu, Some(&join_connecting), 100, PresenceLocale::En);
        assert_eq!(conn_en.details.as_deref(), Some("Main Menu"));
        assert_eq!(conn_en.state.as_deref(), Some("Co-op Connecting"));

        let loopback = CoopPresence {
            mode: CoopPresenceMode::Loopback,
            connected: true,
            player_count: 2,
            max_players: 8,
        };
        let lb_en = format_activity_with_coop(&in_world, Some(&loopback), 100, PresenceLocale::En);
        assert_eq!(lb_en.state.as_deref(), Some("Co-op Loopback · Ocean Beach, Vice City"));
        let lb_de = format_activity_with_coop(&menu, Some(&loopback), 100, PresenceLocale::De);
        assert_eq!(lb_de.state.as_deref(), Some("Koop-Loopback"));

        // Ensure long district strings still respect Discord's 128-char maximum.
        let long_world = PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("A".repeat(140)),
            ..Default::default()
        };
        let clamped = format_activity_with_coop(&long_world, Some(&host), 100, PresenceLocale::En);
        let state = clamped.state.expect("clamped state");
        assert!(state.chars().count() <= MAX_FIELD_CHARS);
        assert!(state.starts_with("Co-op Host (2/8) · "));
    }

    #[test]
    fn sector_world_coords_and_game_clock_decode_match_retail_1021() {
        assert_eq!(
            decode_sector_world_coords(12.5, -4.0, 18.25, 13, -28),
            Some([13.0 * 32.0 + 12.5, -28.0 * 32.0 - 4.0, 18.25])
        );
        assert_eq!(decode_sector_world_coords(f32::NAN, 0.0, 0.0, 0, 0), None);
        assert_eq!(decode_sector_world_coords(0.0, 0.0, 50_000.0, 0, 0), None);

        let valid_dt = GameDateTime {
            weekday: 2,
            day: 14,
            month: 6,
            year: 2026,
            hour: 18,
            minute: 30,
            second: 45,
            ms: 120,
        };
        assert_eq!(parse_game_clock(valid_dt), Some((18, 30)));
        assert_eq!(parse_game_clock(GameDateTime::default()), None);
        assert_eq!(
            parse_game_clock(GameDateTime { hour: 24, ..valid_dt }),
            None
        );
        assert_eq!(
            parse_game_clock(GameDateTime { minute: 60, ..valid_dt }),
            None
        );
    }

    #[test]
    fn discord_rich_presence_v2_enriches_weather_and_time_in_en_and_de_within_128_chars() {
        use crate::coop::{CoopPresence, CoopPresenceMode};
        use larp_game::discord_rpc::MAX_FIELD_CHARS;

        let in_world = PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("Vice Beach".into()),
            region: Some("Vice City".into()),
            mission: Some("Gone Fishing".into()),
            on_mission: true,
            character: Some(Character::Lucia),
            wanted_level: 3,
            travel: Some(TravelMode::Driving),
            ..Default::default()
        };
        let host = CoopPresence {
            mode: CoopPresenceMode::Host,
            connected: true,
            player_count: 2,
            max_players: 8,
        };

        // Morning + Sunny (EN & DE)
        let morning_sun = WorldAmbientInfo {
            clock_hm: Some((8, 15)),
            weather_en: Some("Sunny"),
        };
        let en_m = format_activity_v2(&in_world, None, &morning_sun, 100, PresenceLocale::En);
        assert_eq!(
            en_m.state.as_deref(),
            Some("Vice Beach, Vice City · Lucia · Sunny · Morning 08:15")
        );
        let de_m = format_activity_v2(&in_world, None, &morning_sun, 100, PresenceLocale::De);
        assert_eq!(
            de_m.state.as_deref(),
            Some("Vice Beach, Vice City · Lucia · Sonnig · Morgen 08:15")
        );

        // Afternoon + Overcast, Evening + Rain, Night + Thunderstorm + Co-op (EN & DE)
        for (hm, weather_en, exp_en, exp_de) in [
            ((14, 5), "Overcast", "Overcast · Afternoon 14:05", "Bedeckt · Nachmittag 14:05"),
            ((18, 30), "Rain", "Rain · Evening 18:30", "Regen · Abend 18:30"),
            ((23, 0), "Thunderstorm", "Thunderstorm · Night 23:00", "Gewitter · Nacht 23:00"),
            ((2, 45), "Foggy", "Foggy · Night 02:45", "Neblig · Nacht 02:45"),
        ] {
            let amb = WorldAmbientInfo {
                clock_hm: Some(hm),
                weather_en: Some(weather_en),
            };
            let en = format_activity_v2(&in_world, Some(&host), &amb, 100, PresenceLocale::En);
            let st_en = en.state.as_deref().unwrap();
            assert!(st_en.contains("Co-op Host (2/8)"), "{st_en}");
            assert!(st_en.contains("Vice Beach, Vice City"), "{st_en}");
            assert!(st_en.ends_with(exp_en), "{st_en}");
            assert!(st_en.chars().count() <= MAX_FIELD_CHARS);

            let de = format_activity_v2(&in_world, Some(&host), &amb, 100, PresenceLocale::De);
            let st_de = de.state.as_deref().unwrap();
            assert!(st_de.contains("Koop-Host (2/8)"), "{st_de}");
            assert!(st_de.ends_with(exp_de), "{st_de}");
            assert!(st_de.chars().count() <= MAX_FIELD_CHARS);
        }

        // MainMenu / Loading must NEVER leak world time or weather.
        let menu = PresenceSnapshot {
            mode: GameMode::MainMenu,
            ..Default::default()
        };
        let menu_en = format_activity_v2(&menu, None, &morning_sun, 100, PresenceLocale::En);
        assert_eq!(menu_en.details.as_deref(), Some("Main Menu"));
        assert_eq!(menu_en.state, None);

        // Extremely long district + Co-op + weather + time stays strictly within Discord's 128-char cap.
        let long_world = PresenceSnapshot {
            mode: GameMode::InWorld,
            district: Some("Very Long District Name ".repeat(6)),
            ..Default::default()
        };
        let clamped = format_activity_v2(&long_world, Some(&host), &morning_sun, 100, PresenceLocale::En);
        let clamped_state = clamped.state.unwrap();
        assert!(clamped_state.chars().count() <= MAX_FIELD_CHARS);
        assert!(clamped_state.starts_with("Co-op Host (2/8) · "));
    }
}
