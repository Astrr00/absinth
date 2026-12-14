//! Per-frame script-thread Co-op synchronization engine.
//!
//! Runs strictly on the elected persistent game script thread (`script_vm`):
//! - Reads local player ped / vehicle / clock / weather state and pushes to the UDP mailbox.
//! - Spawns, smoothly interpolates, and cleans up remote peer peds and vehicles with
//!   distance culling (`350 m` despawn / `300 m` spawn) to protect 8 GB VRAM & entity pools.
//! - Synchronizes host weather & clock onto connected clients when enabled.
//! - Publishes a compact live Co-op HUD panel to `larp_gpu::overlay::show_coop`.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use larp_gpu::overlay::{Band, Panel, Row, Span, Tone};

use super::net::{CoopConfig, CoopMailbox, CoopMode, NetSnapshot, RemotePeerView};
use super::protocol::{
    FLAG_DEAD, FLAG_IN_VEHICLE, FLAG_RUNNING, FLAG_SPRINTING, FLAG_SWIMMING, PlayerStatePacket,
    WorldSyncPacket,
};
use super::script_vm::{AsyncSpawner, Entity, PendingSpawn, ScriptVm, SpawnPoll, Vec3, joaat};

/// Distance culling thresholds (meters) with hysteresis to avoid spawn thrash.
const SPAWN_DISTANCE_M: f32 = 300.0;
const DESPAWN_DISTANCE_M: f32 = 350.0;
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
const WORLD_APPLY_INTERVAL: Duration = Duration::from_secs(1);
const LIGHTS_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const MODEL_LOAD_TIMEOUT_FRAMES: u32 = 180;
const BLIP_RETRY_COOLDOWN_FRAMES: u32 = 120;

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
    blip: i32,
    blip_in_veh: bool,
    blip_retry_wait: u32,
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
            blip: 0,
            blip_in_veh: false,
            blip_retry_wait: 0,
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

    fn cleanup(&mut self, vm: &ScriptVm, spawner: &mut AsyncSpawner) {
        if let SpawnPhase::Spawning { task, .. } = std::mem::replace(&mut self.phase, SpawnPhase::Idle) {
            spawner.abandon(task);
        }
        self.remove_blip(vm);
        if self.ped.is_valid() {
            vm.delete_ped(&mut self.ped);
        }
        if self.veh.is_valid() {
            vm.delete_vehicle(&mut self.veh);
        }
        self.ped_model = 0;
        self.veh_model = 0;
        self.seated_in_veh = false;
        self.veh_lights_mode = -1;
        self.cur_vel = [0.0; 3];
        self.prev_target_pos = None;
        self.prev_target_at = None;
        self.has_pose = false;
    }
}

pub struct CoopSyncEngine {
    cfg: CoopConfig,
    mailbox: CoopMailbox,
    spawner: AsyncSpawner,
    slots: HashMap<u8, RemoteSlot>,
    resolved_blip_style: Option<u32>,
    last_tick: Option<Instant>,
    last_hud: Instant,
    hud_visible: bool,
    last_world_apply: Instant,
    last_applied_weather: (u32, u32),
    last_lights_check: Instant,
    night_lights: bool,
    prev_local_pos: Option<[f32; 3]>,
    prev_local_in_veh: bool,
    last_local_pos: [f32; 3],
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
            last_tick: None,
            last_hud: now - HUD_REFRESH_INTERVAL,
            hud_visible: false,
            last_world_apply: now - WORLD_APPLY_INTERVAL,
            last_applied_weather: (0, 0),
            last_lights_check: now - LIGHTS_CHECK_INTERVAL,
            night_lights: false,
            prev_local_pos: None,
            prev_local_in_veh: false,
            last_local_pos: [0.0; 3],
        }
    }

    pub fn last_local_pos(&self) -> [f32; 3] {
        self.last_local_pos
    }

    /// Removes every spawned remote entity and minimap blip cleanly on the script thread.
    pub fn cleanup_all(&mut self, vm: &ScriptVm) {
        let ids: Vec<u8> = self.slots.keys().copied().collect();
        for id in ids {
            if let Some(mut slot) = self.slots.remove(&id) {
                slot.cleanup(vm, &mut self.spawner);
            }
        }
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

        // 1. Read local player state and publish to the UDP worker.
        let local_pos = self.publish_local_state(vm, dt);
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

        // 2b. Handle queued F10 "Teleport to Peer" one-shot action on the elected script thread.
        if teleport_requested {
            self.execute_teleport_to_closest_peer(vm, &snap.peers, local_pos);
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

        // 4. Sync remote peer entities & minimap blips.
        let active_ids: HashSet<u8> = snap.peers.iter().map(|p| p.peer_id).collect();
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
        for peer in &snap.peers {
            if let Some(st) = peer.state {
                let pkt_age_s = now.duration_since(peer.updated_at).as_secs_f32();
                self.sync_remote_peer(vm, peer.peer_id, st, local_pos, dt, pkt_age_s, now);
            }
        }

        // 5. Refresh or hide the compact Co-op HUD panel based on the live F10 toggle.
        if !hud_enabled {
            if self.hud_visible {
                larp_gpu::overlay::hide_coop();
                self.hud_visible = false;
            }
        } else if !self.hud_visible || now.duration_since(self.last_hud) >= HUD_REFRESH_INTERVAL {
            self.last_hud = now;
            let panel = build_coop_hud(&snap, local_pos, &self.slots);
            larp_gpu::overlay::show_coop(panel);
            self.hud_visible = true;
        }
    }

    fn execute_teleport_to_closest_peer(
        &self,
        vm: &ScriptVm,
        peers: &[RemotePeerView],
        local_pos: [f32; 3],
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
        tracing::info!(
            peer_id = peer.peer_id,
            peer_name = %peer.name,
            dist_m = dist.round(),
            in_veh,
            "co-op: teleported beside remote peer"
        );
    }

    fn publish_local_state(&mut self, vm: &ScriptVm, dt: f32) -> [f32; 3] {
        let ped = vm.player_ped_id();
        if !vm.does_entity_exist(ped) {
            self.prev_local_pos = None;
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
                }
            }
        }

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
        };

        let world = if self.cfg.mode == CoopMode::Host && self.mailbox.world_sync_enabled() {
            let (hour, minute, second) = vm.get_clock_hms();
            let (prev_weather, next_weather) = vm.get_weather_hashes();
            Some(WorldSyncPacket { hour, minute, second, prev_weather, next_weather })
        } else {
            None
        };

        self.mailbox.push_local(state, world);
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

    #[allow(clippy::too_many_arguments)]
    fn sync_remote_peer(
        &mut self,
        vm: &ScriptVm,
        peer_id: u8,
        st: PlayerStatePacket,
        local_pos: [f32; 3],
        dt: f32,
        pkt_age_s: f32,
        now: Instant,
    ) {
        let target_pos = if st.in_vehicle() { st.veh_pos } else { st.pos };
        let target_rot = if st.in_vehicle() { st.veh_rot } else { st.rot };
        let target_heading = if st.in_vehicle() { st.veh_heading } else { st.heading };
        let dist = distance_3d(local_pos, target_pos);

        let slot = self.slots.entry(peer_id).or_insert_with(RemoteSlot::new);

        // Hysteresis distance culling: free remote entities AND minimap blip far from the player.
        if dist > DESPAWN_DISTANCE_M {
            if slot.ped.is_valid() || slot.veh.is_valid() || slot.blip != 0 {
                slot.cleanup(vm, &mut self.spawner);
            }
            return;
        }

        // Validate existing entity handles in case the game cleared them (e.g. reload/cutscene).
        if slot.ped.is_valid() && !vm.does_entity_exist(slot.ped) {
            slot.ped = Entity::INVALID;
            slot.ped_model = 0;
            slot.seated_in_veh = false;
        }
        if slot.veh.is_valid() && !vm.does_entity_exist(slot.veh) {
            slot.veh = Entity::INVALID;
            slot.veh_model = 0;
            slot.seated_in_veh = false;
            slot.veh_lights_mode = -1;
        }

        // Advance any in-flight model request or async spawn task.
        self.advance_spawn_phase(vm, peer_id, target_pos, target_heading);
        let slot = self.slots.get_mut(&peer_id).unwrap();

        // Despawn vehicle if peer exited vehicle or changed vehicle model.
        let want_veh = if st.in_vehicle() { st.veh_model } else { 0 };
        if slot.veh.is_valid() && (want_veh == 0 || slot.veh_model != want_veh) {
            vm.delete_vehicle(&mut slot.veh);
            slot.veh_model = 0;
            slot.seated_in_veh = false;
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

        // Apply pose, velocity, and vehicle engine/headlights consistency.
        let desired_lights = if self.night_lights { 2 } else { 0 };
        if slot.veh.is_valid() {
            if slot.ped.is_valid() && !slot.seated_in_veh {
                vm.freeze_entity_position(slot.ped, false);
                vm.set_ped_into_vehicle(slot.ped, slot.veh, -1);
                slot.seated_in_veh = true;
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
                vm.freeze_entity_position(slot.ped, true);
            }
            vm.set_entity_coords_no_offset(slot.ped, Vec3::from_array(next_pos));
            vm.set_entity_heading(slot.ped, next_heading);
            vm.set_entity_velocity(slot.ped, Vec3::from_array(next_vel));
        }

        // Maintain distinct colored minimap blip for each spawned remote peer.
        let has_entity = slot.veh.is_valid() || slot.ped.is_valid();
        let in_veh_now = slot.veh.is_valid();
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
                } else if let Some(created) = self.create_peer_blip(vm, peer_id, next_pos, in_veh_now) {
                    blip = created;
                    blip_in_veh = in_veh_now;
                } else {
                    retry_wait = BLIP_RETRY_COOLDOWN_FRAMES;
                }
            } else {
                let _ = vm.set_blip_coords(blip, Vec3::from_array(next_pos));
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
                            slot.veh_lights_mode = lights_mode;
                        } else {
                            vm.set_blocking_of_non_temporary_events(ent, true);
                            vm.set_ped_can_ragdoll(ent, false);
                            slot.ped = ent;
                            slot.ped_model = model;
                            slot.seated_in_veh = false;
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

fn build_coop_hud(
    snap: &NetSnapshot,
    local_pos: [f32; 3],
    slots: &HashMap<u8, RemoteSlot>,
) -> Panel {
    const COLS: u16 = 34;
    let mut rows = Vec::with_capacity(2 + snap.peers.len().min(7));
    let title = match snap.rtt_ms {
        Some(ms) => format!("CO-OP {}  #{:01}  {ms}ms", snap.mode.label(), snap.self_peer_id),
        None => format!("CO-OP {}  #{:01}", snap.mode.label(), snap.self_peer_id),
    };
    rows.push(Row {
        band: Band::Title,
        spans: vec![
            Span { column: 1, text: truncate_ascii(&title, (COLS - 2) as usize), tone: Tone::Heading },
        ],
    });
    rows.push(Row {
        band: Band::Plain,
        spans: vec![Span {
            column: 1,
            text: truncate_ascii(&snap.status, (COLS - 2) as usize),
            tone: if snap.connected { Tone::Now } else { Tone::Dim },
        }],
    });
    let mut ordered: Vec<&RemotePeerView> = snap.peers.iter().collect();
    ordered.sort_by_key(|p| p.peer_id);
    for peer in ordered.into_iter().take(7) {
        let info = if let Some(st) = peer.state {
            let p = if st.in_vehicle() { st.veh_pos } else { st.pos };
            let dist = distance_3d(local_pos, p).round() as u32;
            let spawned = slots.get(&peer.peer_id).is_some_and(|s| s.ped.is_valid());
            let tag = if st.in_vehicle() { "car" } else { "foot" };
            if spawned {
                format!("{dist}m {tag}")
            } else {
                format!("{dist}m ...")
            }
        } else {
            "sync...".to_owned()
        };
        let line = format!("{}  {}", truncate_ascii(&peer.name, 16), info);
        rows.push(Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 1,
                text: truncate_ascii(&line, (COLS - 2) as usize),
                tone: Tone::Value,
            }],
        });
    }
    Panel { columns: COLS, rows }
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
                updated_at: now,
            },
            RemotePeerView {
                peer_id: 1,
                name: "Near".into(),
                state: Some(PlayerStatePacket { pos: [30.0, 40.0, 10.0], heading: 0.0, ..Default::default() }),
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
}
