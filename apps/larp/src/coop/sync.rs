//! Per-frame script-thread Co-op synchronization engine (Stage 2).
//!
//! Runs strictly on the elected persistent game script thread (`script_vm`):
//! - Reads local player ped / vehicle / seat / weapon / aim / waypoint / clock / weather state
//!   and pushes to the UDP mailbox.
//! - Spawns, smoothly interpolates, and cleans up remote peer peds and vehicles with
//!   distance culling (`350 m` despawn / `300 m` spawn) to protect 8 GB VRAM & entity pools.
//! - Seats remote passengers directly inside the local player's vehicle when within `4.5 m`
//!   sharing the same vehicle model on a distinct seat (`seat_index`), and cleanly detaches /
//!   respawns their own car if they separate beyond `8.0 m` or exit.
//! - Maintains distinct per-peer minimap blips and synced pause-map waypoint blips.
//! - Synchronizes host weather & clock onto connected clients when enabled.
//! - Publishes a compact live 34-column Co-op HUD panel with a rolling event feed to
//!   `larp_gpu::overlay::show_coop`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use larp_gpu::overlay::{Band, Panel, Row, Span, Tone};

use super::net::{CoopConfig, CoopMailbox, CoopMode, NetSnapshot, RemotePeerView};
use super::protocol::{
    AIM_FLAG_AIMING, AIM_FLAG_RELOADING, AIM_FLAG_SHOOTING, FLAG_DEAD, FLAG_IN_VEHICLE,
    FLAG_RUNNING, FLAG_SPRINTING, FLAG_SWIMMING, MAX_PASSENGER_SEAT, PlayerStatePacket,
    SEAT_DRIVER, SEAT_ON_FOOT, WorldSyncPacket,
};
use super::script_vm::{AsyncSpawner, Entity, PendingSpawn, ScriptVm, SpawnPoll, Vec3, joaat};
use super::stage2_natives;

/// Distance culling thresholds (meters) with hysteresis to avoid spawn thrash.
const SPAWN_DISTANCE_M: f32 = 300.0;
const DESPAWN_DISTANCE_M: f32 = 350.0;
/// Shared-vehicle passenger attach/detach proximity hysteresis (meters).
const SHARED_VEH_ATTACH_DIST_M: f32 = 4.5;
const SHARED_VEH_DETACH_DIST_M: f32 = 8.0;
/// Snap directly instead of lerping if target jumps farther than this (e.g. teleport).
const TELEPORT_SNAP_M: f32 = 25.0;
/// Maximum dead-reckoning lead window (seconds) between 25 Hz UDP state packets.
const MAX_EXTRAPOLATION_S: f32 = 0.12;
/// Lateral safety offset (meters) when teleporting beside a remote peer.
const TELEPORT_FOOT_OFFSET_M: f32 = 2.5;
const TELEPORT_VEHICLE_OFFSET_M: f32 = 3.5;
const TELEPORT_Z_CLEARANCE_M: f32 = 0.5;
/// Fallback story player model key (`player_story000_00`) if a peer hasn't reported one yet.
const FALLBACK_PED_MODEL: u64 = 0x6B13_B6B4_3F95_9856;
const HUD_REFRESH_INTERVAL: Duration = Duration::from_millis(250);
const WAYPOINT_POLL_INTERVAL: Duration = Duration::from_millis(150);
const WAYPOINT_CHANGE_EPS_M: f32 = 1.0;
const WORLD_APPLY_INTERVAL: Duration = Duration::from_secs(1);
const LIGHTS_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const MODEL_LOAD_TIMEOUT_FRAMES: u32 = 180;
const BLIP_RETRY_COOLDOWN_FRAMES: u32 = 120;
const EVENT_FEED_MAX: usize = 3;
const EVENT_FEED_TTL: Duration = Duration::from_secs(8);
const EVENT_FEED_FADE_START: Duration = Duration::from_secs(5);

/// Ordered retail 1.0.2.1 blip style candidates for synced peer map waypoints
/// (probed separately from player blips so waypoint markers stay visually distinct).
const WAYPOINT_BLIP_STYLE_CANDIDATES: &[u32] = &[
    joaat("BLIP_STYLE_WAYPOINT"),
    joaat("BLIP_STYLE_OBJECTIVE"),  // 0x1857_A152 (verified in retail exe)
    joaat("BLIP_STYLE_GPS"),
    joaat("BLIP_STYLE_AREA"),
    joaat("BLIP_STYLE_DEBUG_PINK"), // 0x9A7F_B0BF (verified internal BLIP_CREATE caller)
    joaat("BLIP_STYLE_BUDDY"),      // 0x811F_9939 (verified in retail exe)
    0x4575_7068,
    0x7CB9_547E,
    0xF5B0_11D4,
];

/// Ordered retail 1.0.2.1 blip style candidates probed until `MAP::BLIP_ADD_FOR_COORDS`
/// accepts one from the loaded `blip_styles` table (caching the first hit for the session).
const BLIP_STYLE_CANDIDATES: &[u32] = &[
    joaat("BLIP_STYLE_MP_PLAYER"),
    joaat("BLIP_STYLE_FRIENDLY"),
    joaat("BLIP_STYLE_COMPANION"),
    joaat("BLIP_STYLE_BUDDY"),      // 0x811F_9939 (verified in retail exe)
    joaat("BLIP_STYLE_OBJECTIVE"),  // 0x1857_A152 (verified in retail exe)
    0x4575_7068,                    // retail parStructure default blip style
    0x7CB9_547E,                    // retail parStructure default blip style
    0xF5B0_11D4,                    // retail parStructure default blip style
    joaat("BLIP_STYLE_DEBUG_PINK"), // 0x9A7F_B0BF (verified internal BLIP_CREATE caller)
    joaat("BLIP_STYLE_PICKUP"),     // 0xEC97_2124 (verified in retail exe)
    joaat("BLIP_STYLE_ENEMY"),      // 0x318C_617C (verified in retail exe)
];

/// Distinct per-peer minimap color modifier hashes (`peer_id % 8`).
const PEER_COLOR_MODIFIERS: &[u32; 8] = &[
    joaat("BLIP_MODIFIER_MP_COLOR_1"),
    joaat("BLIP_MODIFIER_MP_COLOR_2"),
    joaat("BLIP_MODIFIER_MP_COLOR_3"),
    joaat("BLIP_MODIFIER_MP_COLOR_4"),
    joaat("BLIP_MODIFIER_MP_COLOR_5"),
    joaat("BLIP_MODIFIER_MP_COLOR_6"), // 0x4816_74F4 (verified in retail exe)
    joaat("BLIP_MODIFIER_MP_COLOR_7"),
    joaat("BLIP_MODIFIER_MP_COLOR_8"),
];

/// Secondary named color modifiers tried only if the primary `MP_COLOR_*` modifier isn't loaded.
const PEER_FALLBACK_MODIFIERS: &[u32; 8] = &[
    joaat("BLIP_MODIFIER_ORANGE"), // 0x85C5_9C0F (verified in retail exe)
    joaat("BLIP_MODIFIER_OBJECTIVE"),
    joaat("BLIP_MODIFIER_MP_COLOR_6"),
    joaat("BLIP_MODIFIER_ORANGE"),
    joaat("BLIP_MODIFIER_OBJECTIVE"),
    joaat("BLIP_MODIFIER_MP_COLOR_6"),
    joaat("BLIP_MODIFIER_ORANGE"),
    joaat("BLIP_MODIFIER_OBJECTIVE"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoopEventKind {
    Join,
    Leave,
    Waypoint,
    Teleport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoopEvent {
    pub text: String,
    pub at: Instant,
    pub kind: CoopEventKind,
}

/// Bounded rolling Co-op HUD event feed (max 3 events, dims after 5s, fades out after 8s).
#[derive(Debug, Default)]
pub struct CoopEventFeed {
    events: VecDeque<CoopEvent>,
}

impl CoopEventFeed {
    pub fn push(&mut self, kind: CoopEventKind, text: String, now: Instant) {
        self.prune(now);
        self.events.push_back(CoopEvent { text, at: now, kind });
        while self.events.len() > EVENT_FEED_MAX {
            self.events.pop_front();
        }
    }

    pub fn prune(&mut self, now: Instant) -> bool {
        let before = self.events.len();
        self.events.retain(|e| now.saturating_duration_since(e.at) < EVENT_FEED_TTL);
        self.events.len() != before
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn active(&self, now: Instant) -> Vec<(&CoopEvent, Tone)> {
        self.events
            .iter()
            .filter_map(|e| {
                let age = now.saturating_duration_since(e.at);
                if age >= EVENT_FEED_TTL {
                    return None;
                }
                let tone = if age >= EVENT_FEED_FADE_START {
                    Tone::Dim
                } else {
                    match e.kind {
                        CoopEventKind::Join => Tone::Now,
                        CoopEventKind::Leave => Tone::Later,
                        CoopEventKind::Waypoint | CoopEventKind::Teleport => Tone::Text,
                    }
                };
                Some((e, tone))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct LocalVehicleInfo {
    veh: Entity,
    model: u64,
    pos: [f32; 3],
    seat_index: i8,
    max_passengers: i8,
}

#[derive(Debug)]
enum SpawnPhase {
    Idle,
    RequestingModel { model: u64, is_vehicle: bool, frames: u32 },
    Spawning { model: u64, is_vehicle: bool, task: PendingSpawn },
}

struct RemoteSlot {
    ped: Entity,
    ped_model: u64,
    veh: Entity,
    veh_model: u64,
    seated_in_veh: bool,
    seated_seat: i8,
    /// Active shared-vehicle seating inside the local player's vehicle `(veh, seat_index)`.
    shared_local_veh: Option<(Entity, i8)>,
    applied_weapon_hash: u32,
    blip: i32,
    blip_in_veh: bool,
    blip_retry_wait: u32,
    waypoint_blip: i32,
    waypoint_pos: Option<[f32; 3]>,
    waypoint_retry_wait: u32,
    veh_lights_mode: i32,
    cur_pos: [f32; 3],
    cur_rot: [f32; 3],
    cur_heading: f32,
    cur_vel: [f32; 3],
    prev_target_pos: Option<[f32; 3]>,
    prev_target_at: Option<Instant>,
    has_pose: bool,
    phase: SpawnPhase,
}

impl RemoteSlot {
    fn new() -> Self {
        Self {
            ped: Entity::INVALID,
            ped_model: 0,
            veh: Entity::INVALID,
            veh_model: 0,
            seated_in_veh: false,
            seated_seat: SEAT_ON_FOOT,
            shared_local_veh: None,
            applied_weapon_hash: 0,
            blip: 0,
            blip_in_veh: false,
            blip_retry_wait: 0,
            waypoint_blip: 0,
            waypoint_pos: None,
            waypoint_retry_wait: 0,
            veh_lights_mode: -1,
            cur_pos: [0.0; 3],
            cur_rot: [0.0; 3],
            cur_heading: 0.0,
            cur_vel: [0.0; 3],
            prev_target_pos: None,
            prev_target_at: None,
            has_pose: false,
            phase: SpawnPhase::Idle,
        }
    }

    fn remove_blip(&mut self, vm: &ScriptVm) {
        if self.blip != 0 {
            vm.remove_blip(&mut self.blip);
            self.blip_in_veh = false;
        }
    }

    fn remove_waypoint_blip(&mut self, vm: &ScriptVm) {
        if self.waypoint_blip != 0 {
            vm.remove_blip(&mut self.waypoint_blip);
        }
        self.waypoint_pos = None;
        self.waypoint_retry_wait = 0;
    }

    fn cancel_vehicle_spawn(&mut self, vm: &ScriptVm, spawner: &mut AsyncSpawner) {
        let is_veh_task = matches!(
            self.phase,
            SpawnPhase::RequestingModel { is_vehicle: true, .. }
                | SpawnPhase::Spawning { is_vehicle: true, .. }
        );
        if !is_veh_task {
            return;
        }
        match std::mem::replace(&mut self.phase, SpawnPhase::Idle) {
            SpawnPhase::RequestingModel { model, .. } => {
                vm.set_model_as_no_longer_needed(model);
            }
            SpawnPhase::Spawning { model, task, .. } => {
                spawner.abandon(task);
                vm.set_model_as_no_longer_needed(model);
            }
            SpawnPhase::Idle => {}
        }
    }

    /// Cleans up spawned ped/vehicle and player minimap blip (used for distance culling),
    /// while preserving the peer's synced map waypoint blip across long distances.
    fn cleanup_entities(&mut self, vm: &ScriptVm, spawner: &mut AsyncSpawner) {
        match std::mem::replace(&mut self.phase, SpawnPhase::Idle) {
            SpawnPhase::RequestingModel { model, .. } => {
                vm.set_model_as_no_longer_needed(model);
            }
            SpawnPhase::Spawning { model, task, .. } => {
                spawner.abandon(task);
                vm.set_model_as_no_longer_needed(model);
            }
            SpawnPhase::Idle => {}
        }
        self.remove_blip(vm);
        if self.shared_local_veh.take().is_some() && self.ped.is_valid() {
            stage2_natives::clear_ped_tasks_immediately(vm, self.ped);
        }
        if self.ped.is_valid() {
            vm.delete_ped(&mut self.ped);
        }
        if self.veh.is_valid() {
            vm.delete_vehicle(&mut self.veh);
        }
        self.ped_model = 0;
        self.veh_model = 0;
        self.seated_in_veh = false;
        self.seated_seat = SEAT_ON_FOOT;
        self.applied_weapon_hash = 0;
        self.veh_lights_mode = -1;
        self.cur_vel = [0.0; 3];
        self.prev_target_pos = None;
        self.prev_target_at = None;
        self.has_pose = false;
    }

    /// Full slot cleanup on peer disconnect or Co-op shutdown (entities + all blips).
    fn cleanup(&mut self, vm: &ScriptVm, spawner: &mut AsyncSpawner) {
        self.cleanup_entities(vm, spawner);
        self.remove_waypoint_blip(vm);
    }
}

pub struct CoopSyncEngine {
    cfg: CoopConfig,
    mailbox: CoopMailbox,
    spawner: AsyncSpawner,
    slots: HashMap<u8, RemoteSlot>,
    resolved_blip_style: Option<u32>,
    resolved_waypoint_blip_style: Option<u32>,
    last_tick: Option<Instant>,
    last_hud: Instant,
    hud_visible: bool,
    hud_dirty: bool,
    last_world_apply: Instant,
    last_applied_weather: (u32, u32),
    last_lights_check: Instant,
    night_lights: bool,
    prev_local_pos: Option<[f32; 3]>,
    prev_local_in_veh: bool,
    last_local_pos: [f32; 3],
    last_local_veh: Option<LocalVehicleInfo>,
    last_local_waypoint: Option<[f32; 3]>,
    last_waypoint_poll: Instant,
    known_peers: HashMap<u8, String>,
    known_waypoints: HashMap<u8, Option<[f32; 3]>>,
    event_feed: CoopEventFeed,
}

impl CoopSyncEngine {
    pub fn new(cfg: CoopConfig, mailbox: CoopMailbox) -> Self {
        let now = Instant::now();
        Self {
            cfg,
            mailbox,
            spawner: AsyncSpawner::new(),
            slots: HashMap::new(),
            resolved_blip_style: None,
            resolved_waypoint_blip_style: None,
            last_tick: None,
            last_hud: now - HUD_REFRESH_INTERVAL,
            hud_visible: false,
            hud_dirty: true,
            last_world_apply: now - WORLD_APPLY_INTERVAL,
            last_applied_weather: (0, 0),
            last_lights_check: now - LIGHTS_CHECK_INTERVAL,
            night_lights: false,
            prev_local_pos: None,
            prev_local_in_veh: false,
            last_local_pos: [0.0; 3],
            last_local_veh: None,
            last_local_waypoint: None,
            last_waypoint_poll: now - WAYPOINT_POLL_INTERVAL,
            known_peers: HashMap::new(),
            known_waypoints: HashMap::new(),
            event_feed: CoopEventFeed::default(),
        }
    }

    pub fn last_local_pos(&self) -> [f32; 3] {
        self.last_local_pos
    }

    /// Removes every spawned remote entity and minimap/waypoint blip cleanly on the script thread.
    pub fn cleanup_all(&mut self, vm: &ScriptVm) {
        let ids: Vec<u8> = self.slots.keys().copied().collect();
        for id in ids {
            if let Some(mut slot) = self.slots.remove(&id) {
                slot.cleanup(vm, &mut self.spawner);
            }
        }
        self.known_peers.clear();
        self.known_waypoints.clear();
        self.event_feed.clear();
        self.last_local_veh = None;
        self.last_local_waypoint = None;
        self.spawner.sweep_orphans(vm);
        if self.hud_visible {
            larp_gpu::overlay::hide_coop();
            self.hud_visible = false;
        }
    }

    pub fn tick(&mut self, vm: &ScriptVm, hud_enabled: bool, teleport_requested: bool) {
        let now = Instant::now();
        let dt = self
            .last_tick
            .map_or(1.0 / 60.0, |prev| now.duration_since(prev).as_secs_f32().clamp(0.001, 0.25));
        self.last_tick = Some(now);

        self.spawner.sweep_orphans(vm);

        // 1. Read local player state & map waypoint and publish to the UDP worker.
        let local_pos = self.publish_local_state(vm, dt, now);
        self.last_local_pos = local_pos;

        // Refresh day/night flag for consistent remote vehicle headlights.
        if now.duration_since(self.last_lights_check) >= LIGHTS_CHECK_INTERVAL {
            self.last_lights_check = now;
            let (hour, _, _) = vm.get_clock_hms();
            self.night_lights = !(6..19).contains(&hour);
        }

        // 2. Pull latest network snapshot.
        let Some(snap) = self.mailbox.snapshot() else {
            return;
        };

        // 2a. Update live rolling Co-op event feed (joins, leaves, synced waypoints).
        let active_ids: HashSet<u8> = snap.peers.iter().map(|p| p.peer_id).collect();
        if self.event_feed.prune(now) {
            self.hud_dirty = true;
        }
        self.reconcile_peer_events(&snap.peers, &active_ids, now);

        // 2b. Handle queued F10 "Teleport to Peer" one-shot action on the elected script thread.
        if teleport_requested {
            self.execute_teleport_to_closest_peer(vm, &snap.peers, local_pos, now);
        }

        // 3. Apply host weather & clock on Join clients when live World Sync is enabled.
        if self.cfg.mode == CoopMode::Join
            && self.mailbox.world_sync_enabled()
            && now.duration_since(self.last_world_apply) >= WORLD_APPLY_INTERVAL
            && let Some(ws) = snap.world_sync
        {
            self.last_world_apply = now;
            self.apply_world_sync(vm, ws);
        }

        // 4. Sync remote peer entities, shared-vehicle passengers, and minimap/waypoint blips.
        let gone: Vec<u8> = self
            .slots
            .keys()
            .copied()
            .filter(|id| !active_ids.contains(id))
            .collect();
        for id in gone {
            if let Some(mut slot) = self.slots.remove(&id) {
                slot.cleanup(vm, &mut self.spawner);
            }
        }
        let local_veh = self.last_local_veh;
        for peer in &snap.peers {
            self.sync_peer_waypoint_blip(vm, peer.peer_id, peer.waypoint);
            if let Some(st) = peer.state {
                let pkt_age_s = now.duration_since(peer.updated_at).as_secs_f32();
                self.sync_remote_peer(vm, peer.peer_id, st, local_pos, local_veh, dt, pkt_age_s, now);
            }
        }

        // 5. Refresh or hide the compact Co-op HUD panel based on the live F10 toggle.
        if !hud_enabled {
            if self.hud_visible {
                larp_gpu::overlay::hide_coop();
                self.hud_visible = false;
            }
        } else if !self.hud_visible
            || self.hud_dirty
            || now.duration_since(self.last_hud) >= HUD_REFRESH_INTERVAL
        {
            self.last_hud = now;
            self.hud_dirty = false;
            let panel = build_coop_hud(&snap, local_pos, &self.slots, &self.event_feed, now);
            larp_gpu::overlay::show_coop(panel);
            self.hud_visible = true;
        }
    }

    fn reconcile_peer_events(
        &mut self,
        peers: &[RemotePeerView],
        active_ids: &HashSet<u8>,
        now: Instant,
    ) {
        let departed: Vec<(u8, String)> = self
            .known_peers
            .iter()
            .filter(|(id, _)| !active_ids.contains(id))
            .map(|(&id, name)| (id, name.clone()))
            .collect();
        for (id, name) in departed {
            self.known_peers.remove(&id);
            self.known_waypoints.remove(&id);
            self.event_feed.push(CoopEventKind::Leave, format!("- {name} left"), now);
            self.hud_dirty = true;
        }
        for peer in peers {
            match self.known_peers.get_mut(&peer.peer_id) {
                None => {
                    self.known_peers.insert(peer.peer_id, peer.name.clone());
                    self.event_feed.push(
                        CoopEventKind::Join,
                        format!("+ {} joined", peer.name),
                        now,
                    );
                    self.hud_dirty = true;
                }
                Some(existing_name) => {
                    if existing_name != &peer.name {
                        *existing_name = peer.name.clone();
                    }
                }
            }
            let prev_wp = self.known_waypoints.get(&peer.peer_id).copied().flatten();
            if let Some(cur_pos) = peer.waypoint
                && waypoint_changed(prev_wp, Some(cur_pos))
            {
                self.event_feed.push(
                    CoopEventKind::Waypoint,
                    format!("* {} set waypoint", peer.name),
                    now,
                );
                self.hud_dirty = true;
            }
            self.known_waypoints.insert(peer.peer_id, peer.waypoint);
        }
    }

    fn execute_teleport_to_closest_peer(
        &mut self,
        vm: &ScriptVm,
        peers: &[RemotePeerView],
        local_pos: [f32; 3],
        now: Instant,
    ) {
        let Some((peer, st, dist)) = pick_closest_peer(peers, local_pos) else {
            tracing::info!("co-op: teleport requested, but no remote peer has live coordinates");
            return;
        };
        let ped = vm.player_ped_id();
        if !vm.does_entity_exist(ped) {
            return;
        }
        let in_veh = vm.is_ped_in_any_vehicle(ped);
        let target_ent = if in_veh {
            let veh = vm.get_vehicle_ped_is_using(ped);
            if vm.does_entity_exist(veh) { veh } else { ped }
        } else {
            ped
        };
        let peer_pos = if st.in_vehicle() { st.veh_pos } else { st.pos };
        let peer_heading = if st.in_vehicle() { st.veh_heading } else { st.heading };
        let dest = safe_teleport_destination(peer_pos, peer_heading, in_veh);
        vm.set_entity_coords_no_offset(target_ent, Vec3::from_array(dest));
        vm.set_entity_velocity(target_ent, Vec3::default());
        self.event_feed.push(
            CoopEventKind::Teleport,
            format!("* Teleported to {}", peer.name),
            now,
        );
        self.hud_dirty = true;
        tracing::info!(
            peer_id = peer.peer_id,
            peer_name = %peer.name,
            dist_m = dist.round(),
            in_veh,
            "co-op: teleported beside remote peer"
        );
    }

    fn publish_local_state(&mut self, vm: &ScriptVm, dt: f32, now: Instant) -> [f32; 3] {
        let ped = vm.player_ped_id();
        if !vm.does_entity_exist(ped) {
            self.prev_local_pos = None;
            self.last_local_veh = None;
            return [0.0; 3];
        }
        let pos = vm.get_entity_coords(ped).to_array();
        let rot = vm.get_entity_rotation(ped).to_array();
        let heading = vm.get_entity_heading(ped);
        let speed = vm.get_entity_speed(ped);
        let ped_model = vm.get_entity_model(ped);

        let mut flags = 0u16;
        if vm.is_ped_running(ped) {
            flags |= FLAG_RUNNING;
        }
        if vm.is_ped_sprinting(ped) {
            flags |= FLAG_SPRINTING;
        }
        if vm.is_ped_swimming(ped) {
            flags |= FLAG_SWIMMING;
        }
        if vm.is_ped_dead_or_dying(ped) {
            flags |= FLAG_DEAD;
        }

        let mut veh_model = 0u64;
        let mut veh_pos = pos;
        let mut veh_rot = rot;
        let mut veh_heading = heading;
        let mut active_ent = ped;
        let mut active_pos = pos;
        let mut in_veh = false;
        let mut seat_index = SEAT_ON_FOOT;
        let mut local_veh_info = None;
        if vm.is_ped_in_any_vehicle(ped) {
            let veh = vm.get_vehicle_ped_is_using(ped);
            if vm.does_entity_exist(veh) {
                veh_model = vm.get_entity_model(veh);
                if veh_model != 0 {
                    flags |= FLAG_IN_VEHICLE;
                    veh_pos = vm.get_entity_coords(veh).to_array();
                    veh_rot = vm.get_entity_rotation(veh).to_array();
                    veh_heading = vm.get_entity_heading(veh);
                    active_ent = veh;
                    active_pos = veh_pos;
                    in_veh = true;
                    seat_index = stage2_natives::detect_ped_vehicle_seat(vm, ped, veh);
                    let max_pax = stage2_natives::get_vehicle_max_passengers(vm, veh)
                        .clamp(0, i32::from(MAX_PASSENGER_SEAT))
                        as i8;
                    local_veh_info = Some(LocalVehicleInfo {
                        veh,
                        model: veh_model,
                        pos: veh_pos,
                        seat_index,
                        max_passengers: max_pax,
                    });
                }
            }
        }
        self.last_local_veh = local_veh_info;

        let weapon_hash = stage2_natives::get_local_weapon_hash(vm, ped);
        let aim_flags = stage2_natives::read_local_aim_flags(vm, ped);

        let native_vel = vm.get_entity_velocity(active_ent).to_array();
        let vel = effective_velocity(
            native_vel,
            self.prev_local_pos.filter(|_| self.prev_local_in_veh == in_veh),
            active_pos,
            dt,
        );
        self.prev_local_pos = Some(active_pos);
        self.prev_local_in_veh = in_veh;

        let state = PlayerStatePacket {
            peer_id: 0,
            seq: 0,
            pos,
            rot,
            heading,
            speed,
            ped_model,
            veh_model,
            veh_pos,
            veh_rot,
            veh_heading,
            flags,
            vel,
            seat_index,
            weapon_hash,
            aim_flags,
        };

        let world = if self.cfg.mode == CoopMode::Host && self.mailbox.world_sync_enabled() {
            let (hour, minute, second) = vm.get_clock_hms();
            let (prev_weather, next_weather) = vm.get_weather_hashes();
            Some(WorldSyncPacket { hour, minute, second, prev_weather, next_weather })
        } else {
            None
        };

        self.mailbox.push_local(state, world);

        // Poll pause-map waypoint changes at ~6.5 Hz and push changes to the UDP worker.
        if now.duration_since(self.last_waypoint_poll) >= WAYPOINT_POLL_INTERVAL {
            self.last_waypoint_poll = now;
            let cur_wp = vm.get_waypoint_coords().map(Vec3::to_array);
            if waypoint_changed(self.last_local_waypoint, cur_wp) {
                self.last_local_waypoint = cur_wp;
                self.mailbox.set_local_waypoint(cur_wp);
            }
        }
        pos
    }

    fn apply_world_sync(&mut self, vm: &ScriptVm, ws: WorldSyncPacket) {
        let (lh, lm, _) = vm.get_clock_hms();
        let local_mins = i32::from(lh) * 60 + i32::from(lm);
        let host_mins = i32::from(ws.hour) * 60 + i32::from(ws.minute);
        let diff = circular_minute_diff(local_mins, host_mins);
        if diff > 2 {
            vm.set_clock_time(ws.hour, ws.minute, ws.second);
        }
        if ws.prev_weather != 0
            && ws.next_weather != 0
            && (ws.prev_weather, ws.next_weather) != self.last_applied_weather
        {
            vm.set_curr_weather_state(ws.prev_weather, ws.next_weather);
            self.last_applied_weather = (ws.prev_weather, ws.next_weather);
        }
    }

    fn sync_peer_waypoint_blip(&mut self, vm: &ScriptVm, peer_id: u8, waypoint: Option<[f32; 3]>) {
        let Some(pos) = waypoint else {
            if let Some(slot) = self.slots.get_mut(&peer_id) {
                slot.remove_waypoint_blip(vm);
            }
            return;
        };
        let (mut blip, prev_pos, mut retry_wait) = {
            let slot = self.slots.entry(peer_id).or_insert_with(RemoteSlot::new);
            (slot.waypoint_blip, slot.waypoint_pos, slot.waypoint_retry_wait)
        };
        if blip != 0 && !vm.does_blip_exist(blip) {
            blip = 0;
        }
        if blip == 0 {
            if retry_wait > 0 {
                retry_wait -= 1;
            } else if let Some(created) = self.create_waypoint_blip(vm, peer_id, pos) {
                blip = created;
            } else {
                retry_wait = BLIP_RETRY_COOLDOWN_FRAMES;
            }
        } else if waypoint_changed(prev_pos, Some(pos)) {
            let _ = vm.set_blip_coords(blip, Vec3::from_array(pos));
        }
        if let Some(slot) = self.slots.get_mut(&peer_id) {
            slot.waypoint_blip = blip;
            slot.waypoint_pos = Some(pos);
            slot.waypoint_retry_wait = retry_wait;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_remote_peer(
        &mut self,
        vm: &ScriptVm,
        peer_id: u8,
        st: PlayerStatePacket,
        local_pos: [f32; 3],
        local_veh: Option<LocalVehicleInfo>,
        dt: f32,
        pkt_age_s: f32,
        now: Instant,
    ) {
        let target_pos = if st.in_vehicle() { st.veh_pos } else { st.pos };
        let target_rot = if st.in_vehicle() { st.veh_rot } else { st.rot };
        let target_heading = if st.in_vehicle() { st.veh_heading } else { st.heading };
        let dist = distance_3d(local_pos, target_pos);

        let slot = self.slots.entry(peer_id).or_insert_with(RemoteSlot::new);

        // Hysteresis distance culling: free remote entities AND player blip far from the player
        // (synced map waypoint blips are maintained separately across the whole map).
        if dist > DESPAWN_DISTANCE_M {
            if slot.ped.is_valid() || slot.veh.is_valid() || slot.blip != 0 {
                slot.cleanup_entities(vm, &mut self.spawner);
            }
            return;
        }

        // Validate existing entity handles in case the game cleared them (e.g. reload/cutscene).
        if slot.ped.is_valid() && !vm.does_entity_exist(slot.ped) {
            slot.ped = Entity::INVALID;
            slot.ped_model = 0;
            slot.seated_in_veh = false;
            slot.seated_seat = SEAT_ON_FOOT;
            slot.shared_local_veh = None;
            slot.applied_weapon_hash = 0;
        }
        if slot.veh.is_valid() && !vm.does_entity_exist(slot.veh) {
            slot.veh = Entity::INVALID;
            slot.veh_model = 0;
            slot.seated_in_veh = false;
            slot.seated_seat = SEAT_ON_FOOT;
            slot.veh_lights_mode = -1;
        }

        // Decide whether this remote peer is riding inside the local player's vehicle.
        let shared_seat = local_veh.and_then(|lv| {
            should_share_local_vehicle(
                slot.shared_local_veh.is_some(),
                lv.model,
                lv.seat_index,
                lv.max_passengers,
                lv.pos,
                &st,
            )
            .map(|seat| (lv.veh, seat, lv.pos))
        });

        // Advance any in-flight model request or async spawn task.
        self.advance_spawn_phase(vm, peer_id, target_pos, target_heading);
        let slot = self.slots.get_mut(&peer_id).unwrap();

        // If sharing the local player's vehicle, never spawn or keep a colliding duplicate car.
        let want_veh = if shared_seat.is_some() {
            0
        } else if st.in_vehicle() {
            st.veh_model
        } else {
            0
        };
        if want_veh == 0 {
            slot.cancel_vehicle_spawn(vm, &mut self.spawner);
        }
        if slot.veh.is_valid() && (want_veh == 0 || slot.veh_model != want_veh) {
            if slot.ped.is_valid() && slot.seated_in_veh {
                stage2_natives::clear_ped_tasks_immediately(vm, slot.ped);
            }
            vm.delete_vehicle(&mut slot.veh);
            slot.veh_model = 0;
            slot.seated_in_veh = false;
            slot.seated_seat = SEAT_ON_FOOT;
            slot.veh_lights_mode = -1;
        }

        // Kick off spawn when within spawn radius and no task is in flight.
        if matches!(slot.phase, SpawnPhase::Idle) && dist <= SPAWN_DISTANCE_M && vm.can_spawn() {
            let want_ped = if st.ped_model != 0 { st.ped_model } else { FALLBACK_PED_MODEL };
            if !slot.ped.is_valid() {
                if vm.is_model_valid(want_ped) {
                    vm.request_model(want_ped);
                    slot.phase = SpawnPhase::RequestingModel {
                        model: want_ped,
                        is_vehicle: false,
                        frames: 0,
                    };
                }
            } else if want_veh != 0 && !slot.veh.is_valid() && vm.is_model_valid(want_veh) {
                vm.request_model(want_veh);
                slot.phase = SpawnPhase::RequestingModel {
                    model: want_veh,
                    is_vehicle: true,
                    frames: 0,
                };
            }
        }

        // Derive target velocity (transmitted world velocity with finite-difference fallback).
        let target_vel = if vec3_len_sq(st.vel) > 1e-4 {
            st.vel
        } else if let (Some(prev_pos), Some(prev_at)) = (slot.prev_target_pos, slot.prev_target_at) {
            let sample_dt = now.duration_since(prev_at).as_secs_f32();
            if sample_dt >= 0.01 && distance_3d(prev_pos, target_pos) > 1e-3 {
                finite_diff_velocity(prev_pos, target_pos, sample_dt)
            } else {
                slot.cur_vel
            }
        } else {
            [0.0; 3]
        };
        if slot.prev_target_pos != Some(target_pos) {
            slot.prev_target_pos = Some(target_pos);
            slot.prev_target_at = Some(now);
        }

        // Light dead-reckoning lead using smoothed velocity to eliminate 25 Hz packet stair-stepping.
        let predicted_pos = extrapolate_pos(target_pos, target_vel, pkt_age_s);

        // Interpolate pose & velocity cleanly.
        let (next_pos, next_rot, next_heading, next_vel) = if !slot.has_pose
            || distance_3d(slot.cur_pos, predicted_pos) > TELEPORT_SNAP_M
        {
            (target_pos, target_rot, target_heading, target_vel)
        } else {
            let alpha = smooth_alpha(dt, 14.0);
            let vel_alpha = smooth_alpha(dt, 12.0);
            (
                lerp_vec3(slot.cur_pos, predicted_pos, alpha),
                [
                    lerp_angle_deg(slot.cur_rot[0], target_rot[0], alpha),
                    lerp_angle_deg(slot.cur_rot[1], target_rot[1], alpha),
                    lerp_angle_deg(slot.cur_rot[2], target_rot[2], alpha),
                ],
                lerp_angle_deg(slot.cur_heading, target_heading, alpha),
                lerp_vec3(slot.cur_vel, target_vel, vel_alpha),
            )
        };
        slot.cur_pos = next_pos;
        slot.cur_rot = next_rot;
        slot.cur_heading = next_heading;
        slot.cur_vel = next_vel;
        slot.has_pose = true;

        // Safe verified weapon visual hint when weapon changes on a spawned remote ped.
        if slot.ped.is_valid() && slot.applied_weapon_hash != st.weapon_hash {
            let _ = stage2_natives::try_equip_remote_weapon(vm, slot.ped, st.weapon_hash);
            slot.applied_weapon_hash = st.weapon_hash;
        }

        // Apply pose, shared-vehicle seating, or standalone vehicle/ped kinematics.
        let desired_lights = if self.night_lights { 2 } else { 0 };
        let mut blip_pos = next_pos;
        if let Some((lv, seat, lv_pos)) = shared_seat {
            blip_pos = lv_pos;
            if slot.ped.is_valid() {
                let already_seated = slot.shared_local_veh == Some((lv, seat))
                    && stage2_natives::is_ped_sitting_in_vehicle(vm, slot.ped, lv);
                if !already_seated {
                    if slot.shared_local_veh.is_some() {
                        stage2_natives::clear_ped_tasks_immediately(vm, slot.ped);
                    }
                    let occupant = stage2_natives::get_ped_in_vehicle_seat(vm, lv, i32::from(seat));
                    if !occupant.is_valid() || occupant == slot.ped {
                        vm.freeze_entity_position(slot.ped, false);
                        vm.set_ped_into_vehicle(slot.ped, lv, i32::from(seat));
                        slot.shared_local_veh = Some((lv, seat));
                        slot.seated_in_veh = true;
                        slot.seated_seat = seat;
                    }
                }
            }
        } else {
            // Cleanly detach from the local vehicle if the peer separated > 8 m or exited.
            if slot.shared_local_veh.take().is_some() {
                slot.seated_in_veh = false;
                slot.seated_seat = SEAT_ON_FOOT;
                slot.has_pose = false;
                if slot.ped.is_valid() {
                    stage2_natives::clear_ped_tasks_immediately(vm, slot.ped);
                    vm.freeze_entity_position(slot.ped, true);
                    vm.set_entity_coords_no_offset(slot.ped, Vec3::from_array(target_pos));
                }
            }
            if slot.veh.is_valid() {
                let max_pax = stage2_natives::get_vehicle_max_passengers(vm, slot.veh)
                    .clamp(0, i32::from(MAX_PASSENGER_SEAT)) as i8;
                let desired_seat = if st.seat_index >= 0 {
                    st.seat_index.min(max_pax)
                } else {
                    SEAT_DRIVER
                };
                if slot.ped.is_valid() && (!slot.seated_in_veh || slot.seated_seat != desired_seat) {
                    vm.freeze_entity_position(slot.ped, false);
                    vm.set_ped_into_vehicle(slot.ped, slot.veh, i32::from(desired_seat));
                    slot.seated_in_veh = true;
                    slot.seated_seat = desired_seat;
                }
                if slot.veh_lights_mode != desired_lights {
                    vm.set_vehicle_engine_on(slot.veh, true);
                    vm.set_vehicle_lights(slot.veh, desired_lights);
                    slot.veh_lights_mode = desired_lights;
                }
                vm.set_entity_coords_no_offset(slot.veh, Vec3::from_array(next_pos));
                vm.set_entity_rotation(slot.veh, Vec3::from_array(next_rot));
                vm.set_entity_velocity(slot.veh, Vec3::from_array(next_vel));
            } else if slot.ped.is_valid() {
                if slot.seated_in_veh {
                    slot.seated_in_veh = false;
                    slot.seated_seat = SEAT_ON_FOOT;
                    stage2_natives::clear_ped_tasks_immediately(vm, slot.ped);
                    vm.freeze_entity_position(slot.ped, true);
                }
                vm.set_entity_coords_no_offset(slot.ped, Vec3::from_array(next_pos));
                vm.set_entity_heading(slot.ped, next_heading);
                vm.set_entity_velocity(slot.ped, Vec3::from_array(next_vel));
            }
        }

        // Maintain distinct colored minimap blip for each spawned remote peer.
        let has_entity = slot.veh.is_valid() || slot.ped.is_valid();
        let in_veh_now = slot.veh.is_valid() || slot.shared_local_veh.is_some();
        let mut blip = slot.blip;
        let mut blip_in_veh = slot.blip_in_veh;
        let mut retry_wait = slot.blip_retry_wait;
        if !has_entity {
            if blip != 0 {
                vm.remove_blip(&mut blip);
                blip_in_veh = false;
            }
        } else {
            if blip != 0 && !vm.does_blip_exist(blip) {
                blip = 0;
                blip_in_veh = false;
            }
            if blip == 0 {
                if retry_wait > 0 {
                    retry_wait -= 1;
                } else if let Some(created) = self.create_peer_blip(vm, peer_id, blip_pos, in_veh_now) {
                    blip = created;
                    blip_in_veh = in_veh_now;
                } else {
                    retry_wait = BLIP_RETRY_COOLDOWN_FRAMES;
                }
            } else {
                let _ = vm.set_blip_coords(blip, Vec3::from_array(blip_pos));
                if blip_in_veh != in_veh_now {
                    let _ = vm.set_blip_scale(blip, if in_veh_now { 1.0 } else { 0.85 });
                    blip_in_veh = in_veh_now;
                }
            }
        }
        if let Some(slot) = self.slots.get_mut(&peer_id) {
            slot.blip = blip;
            slot.blip_in_veh = blip_in_veh;
            slot.blip_retry_wait = retry_wait;
        }
    }

    fn create_waypoint_blip(&mut self, vm: &ScriptVm, peer_id: u8, pos: [f32; 3]) -> Option<i32> {
        let vec = Vec3::from_array(pos);
        let blip = if let Some(style) = self.resolved_waypoint_blip_style {
            vm.blip_add_for_coords(style, vec)
        } else {
            let mut created = 0;
            for &style in WAYPOINT_BLIP_STYLE_CANDIDATES {
                let h = vm.blip_add_for_coords(style, vec);
                if h != 0 {
                    self.resolved_waypoint_blip_style = Some(style);
                    tracing::info!(
                        style = format!("{style:#010x}"),
                        "co-op: resolved retail synced waypoint blip style"
                    );
                    created = h;
                    break;
                }
            }
            created
        };
        if blip == 0 {
            return None;
        }
        let (primary_mod, fallback_mod) = peer_blip_modifiers(peer_id);
        if !vm.blip_add_modifier(blip, primary_mod) {
            let _ = vm.blip_add_modifier(blip, fallback_mod);
        }
        let _ = vm.set_blip_scale(blip, 1.15);
        Some(blip)
    }

    fn create_peer_blip(
        &mut self,
        vm: &ScriptVm,
        peer_id: u8,
        pos: [f32; 3],
        in_veh: bool,
    ) -> Option<i32> {
        let vec = Vec3::from_array(pos);
        let blip = if let Some(style) = self.resolved_blip_style {
            vm.blip_add_for_coords(style, vec)
        } else {
            let mut created = 0;
            for &style in BLIP_STYLE_CANDIDATES {
                let h = vm.blip_add_for_coords(style, vec);
                if h != 0 {
                    self.resolved_blip_style = Some(style);
                    tracing::info!(
                        style = format!("{style:#010x}"),
                        "co-op: resolved retail minimap blip style"
                    );
                    created = h;
                    break;
                }
            }
            created
        };
        if blip == 0 {
            return None;
        }
        let (primary_mod, fallback_mod) = peer_blip_modifiers(peer_id);
        if !vm.blip_add_modifier(blip, primary_mod) {
            let _ = vm.blip_add_modifier(blip, fallback_mod);
        }
        let _ = vm.set_blip_scale(blip, if in_veh { 1.0 } else { 0.85 });
        Some(blip)
    }

    fn advance_spawn_phase(
        &mut self,
        vm: &ScriptVm,
        peer_id: u8,
        pos: [f32; 3],
        heading: f32,
    ) {
        let Some(slot) = self.slots.get_mut(&peer_id) else {
            return;
        };
        match std::mem::replace(&mut slot.phase, SpawnPhase::Idle) {
            SpawnPhase::Idle => {}
            SpawnPhase::RequestingModel { model, is_vehicle, frames } => {
                if vm.has_model_loaded(model) {
                    let task = if is_vehicle {
                        self.spawner.start_vehicle(vm, model, Vec3::from_array(pos), heading)
                    } else {
                        self.spawner.start_ped(vm, model, Vec3::from_array(pos), heading)
                    };
                    if let Some(task) = task {
                        slot.phase = SpawnPhase::Spawning { model, is_vehicle, task };
                    } else {
                        vm.set_model_as_no_longer_needed(model);
                    }
                } else if frames + 1 < MODEL_LOAD_TIMEOUT_FRAMES {
                    slot.phase = SpawnPhase::RequestingModel { model, is_vehicle, frames: frames + 1 };
                } else {
                    vm.set_model_as_no_longer_needed(model);
                }
            }
            SpawnPhase::Spawning { model, is_vehicle, mut task } => {
                match self.spawner.poll(vm, &mut task) {
                    SpawnPoll::Pending => {
                        slot.phase = SpawnPhase::Spawning { model, is_vehicle, task };
                    }
                    SpawnPoll::Ready(ent) => {
                        vm.set_model_as_no_longer_needed(model);
                        vm.set_entity_as_mission_entity(ent);
                        vm.set_entity_invincible(ent, true);
                        vm.freeze_entity_position(ent, true);
                        if is_vehicle {
                            let lights_mode = if self.night_lights { 2 } else { 0 };
                            vm.set_vehicle_engine_on(ent, true);
                            vm.set_vehicle_keep_engine_on(ent, true);
                            vm.set_vehicle_lights(ent, lights_mode);
                            vm.set_vehicle_doors_locked(ent, 2);
                            slot.veh = ent;
                            slot.veh_model = model;
                            slot.seated_in_veh = false;
                            slot.seated_seat = SEAT_ON_FOOT;
                            slot.veh_lights_mode = lights_mode;
                        } else {
                            vm.set_blocking_of_non_temporary_events(ent, true);
                            vm.set_ped_can_ragdoll(ent, false);
                            slot.ped = ent;
                            slot.ped_model = model;
                            slot.seated_in_veh = false;
                            slot.seated_seat = SEAT_ON_FOOT;
                            slot.shared_local_veh = None;
                            slot.applied_weapon_hash = 0;
                        }
                        tracing::info!(peer_id, is_vehicle, model = format!("{model:#018x}"), "co-op: spawned remote entity");
                    }
                    SpawnPoll::Failed => {
                        vm.set_model_as_no_longer_needed(model);
                        tracing::debug!(peer_id, is_vehicle, "co-op: async entity spawn did not complete");
                    }
                }
            }
        }
    }
}

/// Formats a compact Stage-2 peer status suffix (`<dist>m drv|pax|foot [aim!|rld|aim|wpn]`).
pub fn format_peer_status_tag(st: &PlayerStatePacket, dist_m: u32) -> String {
    let seat_tag = if st.in_vehicle() {
        if st.is_passenger() { "pax" } else { "drv" }
    } else {
        "foot"
    };
    let combat_tag = if (st.aim_flags & AIM_FLAG_SHOOTING) != 0 {
        " aim!"
    } else if (st.aim_flags & AIM_FLAG_RELOADING) != 0 {
        " rld"
    } else if (st.aim_flags & AIM_FLAG_AIMING) != 0 {
        " aim"
    } else if st.weapon_hash != 0 {
        " wpn"
    } else {
        ""
    };
    format!("{dist_m}m {seat_tag}{combat_tag}")
}

fn build_coop_hud(
    snap: &NetSnapshot,
    local_pos: [f32; 3],
    slots: &HashMap<u8, RemoteSlot>,
    event_feed: &CoopEventFeed,
    now: Instant,
) -> Panel {
    const COLS: u16 = 34;
    const USABLE: usize = (COLS - 2) as usize;
    let active_events = event_feed.active(now);
    let mut rows = Vec::with_capacity(3 + snap.peers.len().min(7) + active_events.len());
    let title = match snap.rtt_ms {
        Some(ms) => format!("CO-OP {}  #{:01}  {ms}ms", snap.mode.label(), snap.self_peer_id),
        None => format!("CO-OP {}  #{:01}", snap.mode.label(), snap.self_peer_id),
    };
    rows.push(Row {
        band: Band::Title,
        spans: vec![Span { column: 1, text: truncate_ascii(&title, USABLE), tone: Tone::Heading }],
    });
    rows.push(Row {
        band: Band::Plain,
        spans: vec![Span {
            column: 1,
            text: truncate_ascii(&snap.status, USABLE),
            tone: if snap.connected { Tone::Now } else { Tone::Dim },
        }],
    });
    let mut ordered: Vec<&RemotePeerView> = snap.peers.iter().collect();
    ordered.sort_by_key(|p| p.peer_id);
    for peer in ordered.into_iter().take(7) {
        let (info, spawned) = if let Some(st) = peer.state {
            let p = if st.in_vehicle() { st.veh_pos } else { st.pos };
            let dist = distance_3d(local_pos, p).round() as u32;
            let is_spawned = slots.get(&peer.peer_id).is_some_and(|s| s.ped.is_valid());
            (format_peer_status_tag(&st, dist), is_spawned)
        } else {
            ("sync...".to_owned(), false)
        };
        let name_budget = USABLE.saturating_sub(info.len() + 2).clamp(4, 16);
        let line = format!("{}  {}", truncate_ascii(&peer.name, name_budget), info);
        rows.push(Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 1,
                text: truncate_ascii(&line, USABLE),
                tone: if spawned { Tone::Value } else { Tone::Dim },
            }],
        });
    }
    if !active_events.is_empty() {
        rows.push(Row { band: Band::Rule, spans: Vec::new() });
        for (ev, tone) in active_events {
            rows.push(Row {
                band: Band::Plain,
                spans: vec![Span { column: 1, text: truncate_ascii(&ev.text, USABLE), tone }],
            });
        }
    }
    Panel { columns: COLS, rows }
}

/// Returns `true` when an optional map waypoint toggled active/inactive or moved by `> 1 m`.
#[inline]
pub fn waypoint_changed(prev: Option<[f32; 3]>, cur: Option<[f32; 3]>) -> bool {
    match (prev, cur) {
        (None, None) => false,
        (Some(a), Some(b)) => distance_3d(a, b) > WAYPOINT_CHANGE_EPS_M,
        _ => true,
    }
}

/// Determines whether a remote peer should be seated directly inside the local player's
/// vehicle at `Some(seat_index)` (attach `< 4.5 m`, detach `>= 8.0 m`, matching vehicle
/// model, distinct valid seat index).
pub fn should_share_local_vehicle(
    currently_shared: bool,
    local_veh_model: u64,
    local_seat: i8,
    local_max_passengers: i8,
    local_veh_pos: [f32; 3],
    remote: &PlayerStatePacket,
) -> Option<i8> {
    if !remote.in_vehicle() || local_veh_model == 0 || remote.veh_model != local_veh_model {
        return None;
    }
    let max_seat = local_max_passengers.clamp(0, MAX_PASSENGER_SEAT);
    if remote.seat_index < SEAT_DRIVER
        || remote.seat_index > max_seat
        || remote.seat_index == local_seat
    {
        return None;
    }
    let threshold = if currently_shared {
        SHARED_VEH_DETACH_DIST_M
    } else {
        SHARED_VEH_ATTACH_DIST_M
    };
    (distance_3d(local_veh_pos, remote.veh_pos) < threshold).then_some(remote.seat_index)
}

fn truncate_ascii(s: &str, max_chars: usize) -> String {
    s.chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else { '?' })
        .take(max_chars)
        .collect()
}

#[inline]
pub fn distance_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
pub fn smooth_alpha(dt: f32, rate: f32) -> f32 {
    (1.0 - (-dt.max(0.0) * rate).exp()).clamp(0.0, 1.0)
}

#[inline]
pub fn lerp_vec3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
pub fn lerp_angle_deg(a: f32, b: f32, t: f32) -> f32 {
    let mut delta = (b - a).rem_euclid(360.0);
    if delta > 180.0 {
        delta -= 360.0;
    }
    (a + delta * t).rem_euclid(360.0)
}

#[inline]
pub fn peer_blip_modifiers(peer_id: u8) -> (u32, u32) {
    let idx = usize::from(peer_id) % PEER_COLOR_MODIFIERS.len();
    (PEER_COLOR_MODIFIERS[idx], PEER_FALLBACK_MODIFIERS[idx])
}

#[inline]
pub fn vec3_len_sq(v: [f32; 3]) -> f32 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}

#[inline]
pub fn finite_diff_velocity(prev: [f32; 3], cur: [f32; 3], dt: f32) -> [f32; 3] {
    if dt <= 1e-4 || distance_3d(prev, cur) > TELEPORT_SNAP_M {
        return [0.0; 3];
    }
    let inv = 1.0 / dt;
    [
        ((cur[0] - prev[0]) * inv).clamp(-250.0, 250.0),
        ((cur[1] - prev[1]) * inv).clamp(-250.0, 250.0),
        ((cur[2] - prev[2]) * inv).clamp(-250.0, 250.0),
    ]
}

#[inline]
pub fn effective_velocity(
    native_vel: [f32; 3],
    prev_pos: Option<[f32; 3]>,
    cur_pos: [f32; 3],
    dt: f32,
) -> [f32; 3] {
    let finite = native_vel.iter().all(|v| v.is_finite());
    if finite && vec3_len_sq(native_vel) > 1e-4 {
        return [
            native_vel[0].clamp(-250.0, 250.0),
            native_vel[1].clamp(-250.0, 250.0),
            native_vel[2].clamp(-250.0, 250.0),
        ];
    }
    prev_pos.map_or([0.0; 3], |prev| finite_diff_velocity(prev, cur_pos, dt))
}

#[inline]
pub fn extrapolate_pos(pos: [f32; 3], vel: [f32; 3], age_s: f32) -> [f32; 3] {
    let lead = age_s.clamp(0.0, MAX_EXTRAPOLATION_S);
    if lead <= 0.0 || vec3_len_sq(vel) > 200.0 * 200.0 {
        return pos;
    }
    [
        pos[0] + vel[0] * lead,
        pos[1] + vel[1] * lead,
        pos[2] + vel[2] * lead,
    ]
}

/// Picks the closest connected remote peer that has reported live coordinates.
pub fn pick_closest_peer(
    peers: &[RemotePeerView],
    local_pos: [f32; 3],
) -> Option<(&RemotePeerView, PlayerStatePacket, f32)> {
    peers
        .iter()
        .filter_map(|peer| {
            let st = peer.state?;
            let p = if st.in_vehicle() { st.veh_pos } else { st.pos };
            Some((peer, st, distance_3d(local_pos, p)))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
}

/// Computes a safe lateral teleport destination beside a remote peer so players
/// never spawn inside the peer's body or vehicle.
pub fn safe_teleport_destination(
    peer_pos: [f32; 3],
    peer_heading_deg: f32,
    local_in_vehicle: bool,
) -> [f32; 3] {
    let lateral = if local_in_vehicle {
        TELEPORT_VEHICLE_OFFSET_M
    } else {
        TELEPORT_FOOT_OFFSET_M
    };
    let rad = peer_heading_deg.to_radians();
    // GTA heading 0 = North (+Y), 90 = West (-X); right-side lateral unit vector is (cos h, sin h).
    let dx = rad.cos() * lateral;
    let dy = rad.sin() * lateral;
    [
        peer_pos[0] + dx,
        peer_pos[1] + dy,
        peer_pos[2] + TELEPORT_Z_CLEARANCE_M,
    ]
}

#[inline]
pub fn circular_minute_diff(a: i32, b: i32) -> i32 {
    let d = (a - b).abs() % 1440;
    d.min(1440 - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortest_angle_lerp_crosses_zero_cleanly() {
        let mid = lerp_angle_deg(350.0, 10.0, 0.5);
        assert!((mid - 0.0).abs() < 0.01 || (mid - 360.0).abs() < 0.01, "got {mid}");
        let rev = lerp_angle_deg(10.0, 350.0, 0.5);
        assert!((rev - 0.0).abs() < 0.01 || (rev - 360.0).abs() < 0.01, "got {rev}");
    }

    #[test]
    fn circular_clock_diff_wraps_across_midnight() {
        assert_eq!(circular_minute_diff(23 * 60 + 59, 0), 1);
        assert_eq!(circular_minute_diff(0, 23 * 60 + 55), 5);
        assert_eq!(circular_minute_diff(12 * 60, 12 * 60 + 2), 2);
    }

    #[test]
    fn smooth_alpha_is_bounded_and_monotonic() {
        let a = smooth_alpha(0.016, 14.0);
        let b = smooth_alpha(0.050, 14.0);
        assert!(a > 0.0 && a < b && b < 1.0);
    }

    #[test]
    fn velocity_extrapolation_and_finite_diff_behave_safely() {
        let v = effective_velocity([0.0, 0.0, 0.0], Some([10.0, 20.0, 30.0]), [11.0, 20.0, 30.0], 0.1);
        assert!((v[0] - 10.0).abs() < 0.01);
        // Large teleport jump suppresses velocity spike.
        assert_eq!(finite_diff_velocity([0.0, 0.0, 0.0], [100.0, 0.0, 0.0], 0.05), [0.0; 3]);
        // Extrapolation clamps lead window to MAX_EXTRAPOLATION_S (0.12s).
        let p = extrapolate_pos([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 1.0);
        assert!((p[0] - 1.2).abs() < 0.01);
    }

    #[test]
    fn closest_peer_and_safe_teleport_offset_place_player_beside_peer() {
        let now = Instant::now();
        let peers = vec![
            RemotePeerView {
                peer_id: 2,
                name: "Far".into(),
                state: Some(PlayerStatePacket { pos: [500.0, 0.0, 10.0], ..Default::default() }),
                waypoint: None,
                updated_at: now,
            },
            RemotePeerView {
                peer_id: 1,
                name: "Near".into(),
                state: Some(PlayerStatePacket { pos: [30.0, 40.0, 10.0], heading: 0.0, ..Default::default() }),
                waypoint: None,
                updated_at: now,
            },
        ];
        let (peer, st, dist) = pick_closest_peer(&peers, [0.0, 0.0, 10.0]).unwrap();
        assert_eq!(peer.name, "Near");
        assert!((dist - 50.0).abs() < 0.01);
        let dest = safe_teleport_destination(st.pos, st.heading, false);
        assert!((distance_3d(st.pos, dest) - (2.5_f32.hypot(0.5))).abs() < 0.01);
        assert!((dest[2] - 10.5).abs() < 0.001);
    }

    #[test]
    fn peer_blip_modifiers_give_distinct_primary_colors_for_all_8_slots() {
        let prim: HashSet<u32> = (0..8u8).map(|id| peer_blip_modifiers(id).0).collect();
        assert_eq!(prim.len(), 8);
    }

    #[test]
    fn shared_vehicle_hysteresis_attaches_below_4_5m_and_detaches_above_8m() {
        let model = 0x1122_3344_5566_7788;
        let local_pos = [100.0, 200.0, 10.0];
        let mut remote = PlayerStatePacket {
            flags: FLAG_IN_VEHICLE,
            veh_model: model,
            veh_pos: [103.0, 200.0, 10.0], // 3.0 m away
            seat_index: 0,
            ..Default::default()
        };
        // Attach when < 4.5m, same model, different valid seat.
        assert_eq!(should_share_local_vehicle(false, model, SEAT_DRIVER, 3, local_pos, &remote), Some(0));
        // Same seat (both drivers) does NOT share.
        let mut same_seat = remote;
        same_seat.seat_index = SEAT_DRIVER;
        assert_eq!(should_share_local_vehicle(false, model, SEAT_DRIVER, 3, local_pos, &same_seat), None);
        // Different model does NOT share.
        assert_eq!(should_share_local_vehicle(false, model + 1, SEAT_DRIVER, 3, local_pos, &remote), None);
        // Seat index exceeding vehicle passenger capacity does NOT share.
        let mut out_of_range = remote;
        out_of_range.seat_index = 4;
        assert_eq!(should_share_local_vehicle(false, model, SEAT_DRIVER, 3, local_pos, &out_of_range), None);
        // Hysteresis: at 6.0 m, won't newly attach, but stays attached if already shared!
        remote.veh_pos = [106.0, 200.0, 10.0];
        assert_eq!(should_share_local_vehicle(false, model, SEAT_DRIVER, 3, local_pos, &remote), None);
        assert_eq!(should_share_local_vehicle(true, model, SEAT_DRIVER, 3, local_pos, &remote), Some(0));
        // Beyond 8.0 m, detaches cleanly.
        remote.veh_pos = [108.5, 200.0, 10.0];
        assert_eq!(should_share_local_vehicle(true, model, SEAT_DRIVER, 3, local_pos, &remote), None);
    }

    #[test]
    fn waypoint_change_detection_filters_sub_meter_jitter() {
        assert!(!waypoint_changed(None, None));
        assert!(waypoint_changed(None, Some([10.0, 20.0, 0.0])));
        assert!(waypoint_changed(Some([10.0, 20.0, 0.0]), None));
        assert!(!waypoint_changed(Some([10.0, 20.0, 0.0]), Some([10.4, 20.3, 0.0])));
        assert!(waypoint_changed(Some([10.0, 20.0, 0.0]), Some([12.0, 20.0, 0.0])));
    }

    #[test]
    fn event_feed_bounds_to_3_events_dims_at_5s_and_expires_at_8s() {
        let t0 = Instant::now();
        let mut feed = CoopEventFeed::default();
        feed.push(CoopEventKind::Join, "+ Alice joined".into(), t0);
        feed.push(CoopEventKind::Waypoint, "* Alice set waypoint".into(), t0 + Duration::from_secs(1));
        feed.push(CoopEventKind::Teleport, "* Teleported to Alice".into(), t0 + Duration::from_secs(2));
        feed.push(CoopEventKind::Leave, "- Bob left".into(), t0 + Duration::from_secs(3));

        // Capped at last 3 events (oldest "+ Alice joined" evicted).
        let at_3s = feed.active(t0 + Duration::from_secs(3));
        assert_eq!(at_3s.len(), 3);
        assert_eq!(at_3s[0].0.text, "* Alice set waypoint");
        assert_eq!(at_3s[0].1, Tone::Text);
        assert_eq!(at_3s[2].0.text, "- Bob left");
        assert_eq!(at_3s[2].1, Tone::Later);

        // At t0 + 6s: event from t0+1s is 5s old -> dims to Tone::Dim; event from t0+3s is 3s old -> Tone::Later.
        let at_6s = feed.active(t0 + Duration::from_secs(6));
        assert_eq!(at_6s.len(), 3);
        assert_eq!(at_6s[0].1, Tone::Dim);
        assert_eq!(at_6s[2].1, Tone::Later);

        // At t0 + 9s: event from t0+1s (age 8s) expired, leaving 2 events.
        assert!(feed.prune(t0 + Duration::from_secs(9)));
        let at_9s = feed.active(t0 + Duration::from_secs(9));
        assert_eq!(at_9s.len(), 2);

        // At t0 + 12s: all events expired.
        assert!(feed.prune(t0 + Duration::from_secs(12)));
        assert!(feed.active(t0 + Duration::from_secs(12)).is_empty());
    }

    #[test]
    fn coop_hud_formats_drv_pax_aim_indicators_and_event_feed_within_34_cols() {
        let now = Instant::now();
        let mut feed = CoopEventFeed::default();
        feed.push(CoopEventKind::Join, "+ Lucia joined".into(), now);
        feed.push(CoopEventKind::Waypoint, "* Lucia set waypoint".into(), now);

        let snap = NetSnapshot {
            mode: CoopMode::Host,
            connected: true,
            status: "Host :27060 (3/8)".into(),
            self_peer_id: 0,
            rtt_ms: Some(12),
            peers: vec![
                RemotePeerView {
                    peer_id: 1,
                    name: "Lucia".into(),
                    state: Some(PlayerStatePacket {
                        pos: [10.0, 0.0, 0.0],
                        veh_pos: [10.0, 0.0, 0.0],
                        veh_model: 0xAA,
                        flags: FLAG_IN_VEHICLE,
                        seat_index: 0, // passenger
                        aim_flags: AIM_FLAG_AIMING,
                        ..Default::default()
                    }),
                    waypoint: Some([500.0, 500.0, 20.0]),
                    updated_at: now,
                },
                RemotePeerView {
                    peer_id: 2,
                    name: "VeryLongPlayerName1234".into(),
                    state: Some(PlayerStatePacket {
                        pos: [25.0, 0.0, 0.0],
                        veh_pos: [25.0, 0.0, 0.0],
                        veh_model: 0xBB,
                        flags: FLAG_IN_VEHICLE,
                        seat_index: SEAT_DRIVER,
                        aim_flags: AIM_FLAG_SHOOTING,
                        ..Default::default()
                    }),
                    waypoint: None,
                    updated_at: now,
                },
            ],
            world_sync: None,
        };
        let panel = build_coop_hud(&snap, [0.0; 3], &HashMap::new(), &feed, now);
        assert_eq!(panel.columns, 34);
        let texts: Vec<&str> = panel
            .rows
            .iter()
            .flat_map(|r| r.spans.iter().map(|s| s.text.as_str()))
            .collect();
        for t in &texts {
            assert!(t.len() <= 32, "HUD row exceeds 32 usable columns: {t:?}");
        }
        assert!(texts.iter().any(|t| t.contains("10m pax aim")), "got {texts:?}");
        assert!(texts.iter().any(|t| t.contains("25m drv aim!")), "got {texts:?}");
        assert!(texts.contains(&"+ Lucia joined"), "got {texts:?}");
        assert!(texts.contains(&"* Lucia set waypoint"), "got {texts:?}");
        assert!(panel.rows.iter().any(|r| r.band == Band::Rule));
    }

    #[test]
    fn peer_status_tags_and_reconcile_events_cover_all_stage2_transitions() {
        let on_foot = PlayerStatePacket {
            weapon_hash: 0x1234,
            ..Default::default()
        };
        assert_eq!(format_peer_status_tag(&on_foot, 12), "12m foot wpn");
        let reloading = PlayerStatePacket {
            aim_flags: AIM_FLAG_RELOADING,
            ..Default::default()
        };
        assert_eq!(format_peer_status_tag(&reloading, 5), "5m foot rld");
        let unarmed = PlayerStatePacket::default();
        assert_eq!(format_peer_status_tag(&unarmed, 0), "0m foot");

        let cfg = CoopConfig {
            mode: CoopMode::Host,
            addr: "127.0.0.1".into(),
            port: 0,
            name: super::super::protocol::NameBuf::from_str_clean("Host"),
            sync_world: false,
            hud: false,
        };
        let mb = CoopMailbox::new(CoopMode::Host, "Host".into());
        let mut engine = CoopSyncEngine::new(cfg, mb);
        let t0 = Instant::now();

        let p1 = RemotePeerView {
            peer_id: 1,
            name: "Jason".into(),
            state: None,
            waypoint: None,
            updated_at: t0,
        };
        engine.reconcile_peer_events(std::slice::from_ref(&p1), &HashSet::from([1]), t0);
        assert_eq!(engine.event_feed.active(t0)[0].0.text, "+ Jason joined");

        let p1_wp = RemotePeerView { waypoint: Some([100.0, 200.0, 10.0]), ..p1 };
        engine.reconcile_peer_events(
            std::slice::from_ref(&p1_wp),
            &HashSet::from([1]),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(
            engine.event_feed.active(t0 + Duration::from_secs(1))[1].0.text,
            "* Jason set waypoint"
        );

        engine.reconcile_peer_events(&[], &HashSet::new(), t0 + Duration::from_secs(2));
        let active = engine.event_feed.active(t0 + Duration::from_secs(2));
        assert_eq!(active.len(), 3);
        assert_eq!(active[2].0.text, "- Jason left");
    }
}
