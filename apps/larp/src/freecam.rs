//! In-Game Photo-Studio Pro 6-DoF Free-Cam on retail GTA VI `1.0.2.1`.
//!
//! Uses machine-level verified retail `1.0.2.1` camera natives in
//! `script_vm.rs`:
//! - `Cam` handles are 1-cell `i32` (`>= 0` valid, `-1` invalid).
//! - Rotations are **radians** (`EULER_YXZ`, `rot_order = 2`, `(pitch, roll, yaw)`),
//!   matching `MatrixToEuler` (`0x141B4F1D0`) and `EulerToMatrix` (`0x141B3AEA0`).
//! - FOV is **degrees** clamped to `[1.0, 130.0]`.
//!
//! While Free-Cam is active:
//! - Initializes at the player's current gameplay camera position, rotation, and FOV.
//! - Freezes the player ped (and active vehicle if seated) via
//!   `FREEZE_ENTITY_POSITION` so the player never wanders or falls off ledges.
//! - Reads smooth 6-DoF keyboard (`GetAsyncKeyState`) and mouse delta
//!   (`gameinput::take_freecam_mouse_delta`) ONLY while the game window is
//!   focused and the F10 menu is closed:
//!   - `W/A/S/D`: forward/strafe relative to camera orientation
//!   - `Space/Ctrl`: vertical up/down (world `+Z`/`-Z`)
//!   - `Shift` (3x fast), `Alt` (0.25x slow)
//!   - `Q/E`: roll left/right (`R` resets roll to `0`)
//!   - Arrow keys + mouse delta: smooth yaw/pitch look (pitch clamped to `±89°`)
//! - On toggle Off or shutdown: cleanly disables script camera rendering
//!   (`RENDER_SCRIPT_CAMS(false, ...)`), destroys the camera (`DESTROY_CAM`),
//!   unfreezes the player ped/vehicle, and releases input ownership.

use std::f32::consts::PI;
use std::time::{Duration, Instant};

use larp_gpu::overlay::{Band, Panel, Row, Span, Tone};
use larp_hle::modules::gameinput;
use larp_hle::settings::{WorldFreeCamFov, WorldFreeCamSpeed};

use crate::coop::script_vm::{Entity, ScriptVm, Vec3, joaat};

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(vkey: i32) -> i16;
}

/// Verified RAGE Euler rotation order (`EULER_YXZ` fast path at `0x141B4F20F`).
pub const ROT_ORDER_YXZ: i32 = 2;

/// Base linear Free-Cam movement speed in meters/second at `1.0x`.
pub const BASE_MOVE_SPEED_MPS: f32 = 14.0;
/// `Shift` fast speed modifier.
pub const FAST_MULTIPLIER: f32 = 3.0;
/// `Alt` precision slow modifier.
pub const SLOW_MULTIPLIER: f32 = 0.25;
/// Arrow-key look angular speed in radians/second.
pub const ARROW_LOOK_SPEED_RAD_S: f32 = 1.65;
/// `Q/E` roll angular speed in radians/second.
pub const ROLL_SPEED_RAD_S: f32 = 1.15;
/// Mouse look sensitivity in radians per pixel.
pub const MOUSE_SENSITIVITY_RAD_PER_PX: f32 = 0.0024;
/// Vertical pitch clamp (`±89°` in radians) to prevent gimbal flip.
pub const MAX_PITCH_RAD: f32 = 89.0 * PI / 180.0;
/// Maximum step delta time in seconds so frame hitches never launch the camera.
pub const MAX_STEP_DT_SECS: f32 = 0.1;

const TOAST_DURATION: Duration = Duration::from_millis(1500);

/// Candidate camera metadata hashes accepted by `CREATE_CAMERA_WITH_PARAMS` /
/// `CREATE_CAMERA` (`camScriptedCamera` subclasses in `camMetadataStore`).
const SCRIPTED_CAM_HASH_NAMES: [&str; 3] = [
    "DEFAULT_SCRIPTED_CAMERA",
    "DEFAULT_SCRIPTED_FLY_CAMERA",
    "SCRIPTED_CAMERA",
];

/// Camera world pose with Euler angles in **radians** (`EULER_YXZ`) and FOV in **degrees**.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeCamPose {
    pub pos: [f32; 3],
    pub pitch: f32,
    pub roll: f32,
    pub yaw: f32,
    pub fov_deg: f32,
}

impl FreeCamPose {
    pub fn new(pos: [f32; 3], rot_rad: [f32; 3], fov_deg: f32) -> Self {
        Self {
            pos,
            pitch: rot_rad[0].clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD),
            roll: wrap_angle_rad(rot_rad[1]),
            yaw: wrap_angle_rad(rot_rad[2]),
            fov_deg: if fov_deg.is_finite() {
                fov_deg.clamp(1.0, 130.0)
            } else {
                50.0
            },
        }
    }

    pub fn pos_vec3(self) -> Vec3 {
        Vec3::new(self.pos[0], self.pos[1], self.pos[2])
    }

    pub fn rot_vec3(self) -> Vec3 {
        Vec3::new(self.pitch, self.roll, self.yaw)
    }
}

/// Orthonormal world-space basis vectors matching retail `1.0.2.1`
/// `EulerToMatrix` (`order = 2`, `0x141B3B195..0x141B3B201`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeCamBasis {
    pub right: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
}

/// Computes exact RAGE `EULER_YXZ` (`rot_order = 2`) right/forward/up basis
/// vectors for `(pitch, roll, yaw)` in **radians**.
///
/// At `(0, 0, 0)`: `right = +X`, `forward = +Y`, `up = +Z`.
pub fn camera_basis(pitch: f32, roll: f32, yaw: f32) -> FreeCamBasis {
    let (sx, cx) = pitch.sin_cos();
    let (sy, cy) = roll.sin_cos();
    let (sz, cz) = yaw.sin_cos();
    FreeCamBasis {
        right: [
            cy * cz - sx * sy * sz,
            cy * sz + sx * sy * cz,
            -cx * sy,
        ],
        forward: [-cx * sz, cx * cz, sx],
        up: [
            sy * cz + sx * cy * sz,
            sy * sz - sx * cy * cz,
            cx * cy,
        ],
    }
}

/// Wraps an angle in radians into `(-PI, PI]`.
pub fn wrap_angle_rad(mut angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    let tau = 2.0 * PI;
    angle = (angle + PI).rem_euclid(tau) - PI;
    if angle <= -PI { PI } else { angle }
}

/// Sampled 6-DoF Free-Cam control state for one tick.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FreeCamInput {
    /// `+1.0` = `W` forward, `-1.0` = `S` backward.
    pub forward: f32,
    /// `+1.0` = `D` right, `-1.0` = `A` left.
    pub right: f32,
    /// `+1.0` = `Space` up, `-1.0` = `Ctrl` down.
    pub up: f32,
    /// `+1.0` = Left arrow (CCW / +yaw), `-1.0` = Right arrow (CW / -yaw).
    pub look_yaw: f32,
    /// `+1.0` = Up arrow (+pitch), `-1.0` = Down arrow (-pitch).
    pub look_pitch: f32,
    /// `+1.0` = `E` roll CW, `-1.0` = `Q` roll CCW.
    pub roll_dir: f32,
    /// `R` resets roll to `0.0`.
    pub reset_roll: bool,
    /// `Shift` = 3x speed multiplier.
    pub fast: bool,
    /// `Alt` = 0.25x speed multiplier.
    pub slow: bool,
    /// Mouse horizontal delta in pixels (`+` = right -> decreases yaw).
    pub mouse_dx: i32,
    /// Mouse vertical delta in pixels (`+` = down -> decreases pitch unless inverted).
    pub mouse_dy: i32,
}

/// Integrates one frame of 6-DoF Free-Cam look, roll, and movement.
pub fn step_pose(
    pose: &mut FreeCamPose,
    input: FreeCamInput,
    dt_secs: f32,
    speed_mul: f32,
    invert_y: bool,
) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return;
    }
    let dt = dt_secs.clamp(0.0, MAX_STEP_DT_SECS);

    // 1. Yaw & Pitch (arrows + mouse delta).
    let yaw_delta = input.look_yaw * ARROW_LOOK_SPEED_RAD_S * dt
        - (input.mouse_dx as f32) * MOUSE_SENSITIVITY_RAD_PER_PX;
    let dy_sign = if invert_y { 1.0 } else { -1.0 };
    let pitch_delta = input.look_pitch * ARROW_LOOK_SPEED_RAD_S * dt
        + (input.mouse_dy as f32) * MOUSE_SENSITIVITY_RAD_PER_PX * dy_sign;

    pose.yaw = wrap_angle_rad(pose.yaw + yaw_delta);
    pose.pitch = (pose.pitch + pitch_delta).clamp(-MAX_PITCH_RAD, MAX_PITCH_RAD);

    // 2. Roll (Q/E, with R resetting roll cleanly to 0).
    if input.reset_roll {
        pose.roll = 0.0;
    } else if input.roll_dir != 0.0 {
        pose.roll = wrap_angle_rad(pose.roll + input.roll_dir * ROLL_SPEED_RAD_S * dt);
    }

    // 3. 6-DoF translation (WASD along camera forward/right, Space/Ctrl along world Z).
    let basis = camera_basis(pose.pitch, pose.roll, pose.yaw);
    let mut move_vec = [
        basis.forward[0] * input.forward + basis.right[0] * input.right,
        basis.forward[1] * input.forward + basis.right[1] * input.right,
        basis.forward[2] * input.forward + basis.right[2] * input.right + input.up,
    ];
    let len_sq =
        move_vec[0] * move_vec[0] + move_vec[1] * move_vec[1] + move_vec[2] * move_vec[2];
    if len_sq > 1.0 {
        let inv_len = len_sq.sqrt().recip();
        move_vec[0] *= inv_len;
        move_vec[1] *= inv_len;
        move_vec[2] *= inv_len;
    }

    let mod_mul = match (input.fast, input.slow) {
        (true, false) => FAST_MULTIPLIER,
        (false, true) => SLOW_MULTIPLIER,
        _ => 1.0,
    };
    let speed = BASE_MOVE_SPEED_MPS * speed_mul.max(0.05) * mod_mul;
    for i in 0..3 {
        pose.pos[i] += move_vec[i] * speed * dt;
    }
}

/// High-level script-thread transition decided by [`FreeCamState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeCamAction {
    Idle,
    Activate,
    Update,
    Deactivate,
}

/// Pure state machine tracking Free-Cam lifecycle, presets, and owned handles.
#[derive(Debug)]
pub struct FreeCamState {
    pub requested: bool,
    pub speed: WorldFreeCamSpeed,
    pub fov: WorldFreeCamFov,
    pub fov_dirty: bool,
    pub active_cam: Option<i32>,
    pub frozen_ped: Option<Entity>,
    pub frozen_vehicle: Option<Entity>,
    pub pose: Option<FreeCamPose>,
    pub last_tick: Option<Instant>,
}

impl Default for FreeCamState {
    fn default() -> Self {
        Self::new()
    }
}

impl FreeCamState {
    pub const fn new() -> Self {
        Self {
            requested: false,
            speed: WorldFreeCamSpeed::Normal,
            fov: WorldFreeCamFov::Fov50,
            fov_dirty: false,
            active_cam: None,
            frozen_ped: None,
            frozen_vehicle: None,
            pose: None,
            last_tick: None,
        }
    }

    /// True whenever the script-VM tick must stay armed for Free-Cam.
    pub const fn needs_script_tick(&self) -> bool {
        self.requested || self.active_cam.is_some()
    }

    /// Sets the user's Free-Cam toggle (`On` / `Off`).
    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        self.requested = enabled;
        self.needs_script_tick()
    }

    /// Updates the speed preset (`0.5x`..`4.0x`).
    pub fn set_speed(&mut self, speed: WorldFreeCamSpeed) {
        self.speed = speed;
    }

    /// Updates the vertical FOV preset (`35`..`95`) and marks it for immediate
    /// application on the next active Free-Cam tick.
    pub fn set_fov(&mut self, fov: WorldFreeCamFov) {
        self.fov = fov;
        self.fov_dirty = true;
    }

    /// Computes the next lifecycle action for the current script-thread tick.
    pub const fn next_action(&self) -> FreeCamAction {
        match (self.requested, self.active_cam.is_some()) {
            (true, false) => FreeCamAction::Activate,
            (true, true) => FreeCamAction::Update,
            (false, true) => FreeCamAction::Deactivate,
            (false, false) => FreeCamAction::Idle,
        }
    }

    /// Records a successfully created scripted camera and initial pose.
    pub fn on_activated(
        &mut self,
        cam: i32,
        pose: FreeCamPose,
        frozen_ped: Option<Entity>,
        frozen_vehicle: Option<Entity>,
        now: Instant,
    ) {
        self.active_cam = Some(cam);
        self.frozen_ped = frozen_ped;
        self.frozen_vehicle = frozen_vehicle;
        self.pose = Some(pose);
        if !self.fov_dirty {
            self.fov = WorldFreeCamFov::nearest(pose.fov_deg);
        }
        self.last_tick = Some(now);
    }

    /// Clears active handles after deactivation or failure.
    pub fn on_deactivated(&mut self) {
        self.requested = false;
        self.active_cam = None;
        self.frozen_ped = None;
        self.frozen_vehicle = None;
        self.pose = None;
        self.last_tick = None;
        self.fov_dirty = false;
    }
}

#[inline]
fn key_down(vk: i32) -> bool {
    // SAFETY: plain Win32 key-state query.
    unsafe { GetAsyncKeyState(vk) < 0 }
}

fn poll_host_input() -> FreeCamInput {
    const VK_SHIFT: i32 = 0x10;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12; // Alt
    const VK_SPACE: i32 = 0x20;
    const VK_LEFT: i32 = 0x25;
    const VK_UP: i32 = 0x26;
    const VK_RIGHT: i32 = 0x27;
    const VK_DOWN: i32 = 0x28;

    let axis = |pos_vk: i32, neg_vk: i32| {
        f32::from(u8::from(key_down(pos_vk))) - f32::from(u8::from(key_down(neg_vk)))
    };
    let (mouse_dx, mouse_dy) = gameinput::take_freecam_mouse_delta();
    FreeCamInput {
        forward: axis(i32::from(b'W'), i32::from(b'S')),
        right: axis(i32::from(b'D'), i32::from(b'A')),
        up: axis(VK_SPACE, VK_CONTROL),
        look_yaw: axis(VK_LEFT, VK_RIGHT),
        look_pitch: axis(VK_UP, VK_DOWN),
        roll_dir: axis(i32::from(b'E'), i32::from(b'Q')),
        reset_roll: key_down(i32::from(b'R')),
        fast: key_down(VK_SHIFT),
        slow: key_down(VK_MENU),
        mouse_dx,
        mouse_dy,
    }
}

fn show_freecam_toast(text: &str, tone: Tone) {
    let columns = (text.chars().count() as u16).saturating_add(4).max(20);
    let panel = Panel {
        columns,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 2,
                text: text.to_owned(),
                tone,
            }],
        }],
    };
    larp_gpu::overlay::show_timed_toast(panel, TOAST_DURATION);
}

fn create_script_camera(vm: &ScriptVm, pose: FreeCamPose) -> i32 {
    for name in SCRIPTED_CAM_HASH_NAMES {
        let hash = joaat(name);
        let cam = vm.create_camera_with_params(
            hash,
            pose.pos_vec3(),
            pose.rot_vec3(),
            pose.fov_deg,
            true,
            ROT_ORDER_YXZ,
        );
        if cam >= 0 {
            tracing::info!(
                cam,
                cam_type = name,
                hash = format!("{hash:#010x}"),
                "freecam: created scripted camera via CREATE_CAMERA_WITH_PARAMS"
            );
            return cam;
        }
    }
    for name in SCRIPTED_CAM_HASH_NAMES {
        let hash = joaat(name);
        let cam = vm.create_camera(hash, true);
        if cam >= 0 {
            vm.set_cam_coord(cam, pose.pos_vec3(), true);
            vm.set_cam_rot(cam, pose.rot_vec3(), ROT_ORDER_YXZ, true);
            vm.set_cam_fov(cam, pose.fov_deg);
            tracing::info!(
                cam,
                cam_type = name,
                hash = format!("{hash:#010x}"),
                "freecam: created scripted camera via CREATE_CAMERA fallback"
            );
            return cam;
        }
    }
    -1
}

fn cleanup_cam_and_entities(
    vm: &ScriptVm,
    cam: i32,
    frozen_ped: Option<Entity>,
    frozen_vehicle: Option<Entity>,
) {
    vm.render_script_cams(false, false, 0, true, false, 0);
    if cam >= 0 && vm.does_cam_exist(cam) {
        vm.set_cam_active(cam, false);
        vm.destroy_cam(cam, false);
        if vm.does_cam_exist(cam) {
            vm.destroy_cam(cam, true);
        }
    }
    let current_ped = vm.player_ped_id();
    if let Some(ped) = frozen_ped
        && vm.does_entity_exist(ped)
    {
        vm.freeze_entity_position(ped, false);
    }
    if vm.does_entity_exist(current_ped) && frozen_ped != Some(current_ped) {
        vm.freeze_entity_position(current_ped, false);
    }
    if let Some(veh) = frozen_vehicle
        && vm.does_entity_exist(veh)
    {
        vm.freeze_entity_position(veh, false);
    }
    gameinput::set_freecam_active(false);
}

/// Executes one script-thread tick for Free-Cam. Safe to call whenever
/// [`FreeCamState::needs_script_tick`] is true.
pub fn tick_on_vm(vm: &ScriptVm, state: &mut FreeCamState) {
    match state.next_action() {
        FreeCamAction::Idle => {}
        FreeCamAction::Activate => {
            let Some(coord) = vm.get_gameplay_cam_coord() else {
                tracing::warn!("freecam: gameplay camera coordinates unavailable");
                state.on_deactivated();
                show_freecam_toast("Free-Cam unavailable", Tone::Later);
                return;
            };
            let rot = vm.get_gameplay_cam_rot(ROT_ORDER_YXZ).unwrap_or_default();
            let initial_fov = if state.fov_dirty {
                state.fov.degrees()
            } else {
                vm.get_gameplay_cam_fov().unwrap_or(50.0)
            };
            let pose = FreeCamPose::new(coord.to_array(), rot.to_array(), initial_fov);
            let cam = create_script_camera(vm, pose);
            if cam < 0 {
                tracing::warn!("freecam: could not create scripted camera on 1.0.2.1");
                state.on_deactivated();
                show_freecam_toast("Free-Cam unavailable", Tone::Later);
                return;
            }

            vm.set_cam_active(cam, true);
            vm.render_script_cams(true, false, 0, true, false, 0);

            let ped = vm.player_ped_id();
            let frozen_ped = if vm.does_entity_exist(ped) {
                vm.freeze_entity_position(ped, true);
                Some(ped)
            } else {
                None
            };
            let frozen_vehicle = if let Some(p) = frozen_ped
                && vm.is_ped_in_any_vehicle(p)
            {
                let veh = vm.get_vehicle_ped_is_using(p);
                if vm.does_entity_exist(veh) {
                    vm.freeze_entity_position(veh, true);
                    Some(veh)
                } else {
                    None
                }
            } else {
                None
            };

            state.on_activated(cam, pose, frozen_ped, frozen_vehicle, Instant::now());
            state.fov_dirty = false;
            gameinput::set_freecam_active(true);
            show_freecam_toast("Free-Cam active (WASD/Arrows/Q/E)", Tone::Now);
        }
        FreeCamAction::Update => {
            let Some(cam) = state.active_cam else {
                return;
            };
            if !vm.does_cam_exist(cam) {
                tracing::info!(cam, "freecam: script camera no longer exists; restoring gameplay camera");
                let (ped, veh) = (state.frozen_ped, state.frozen_vehicle);
                cleanup_cam_and_entities(vm, -1, ped, veh);
                state.on_deactivated();
                show_freecam_toast("Free-Cam off", Tone::Value);
                return;
            }

            let now = Instant::now();
            let dt = state
                .last_tick
                .map_or(1.0 / 60.0, |prev| now.saturating_duration_since(prev).as_secs_f32());
            state.last_tick = Some(now);

            let Some(pose) = state.pose.as_mut() else {
                return;
            };

            if gameinput::freecam_can_steer() {
                let input = poll_host_input();
                let invert_y = gameinput::freecam_invert_y();
                step_pose(pose, input, dt, state.speed.multiplier(), invert_y);
            } else {
                // Drain mouse deltas while F10 is open or unfocused so resuming never snaps.
                let _ = gameinput::take_freecam_mouse_delta();
            }

            if state.fov_dirty {
                pose.fov_deg = state.fov.degrees();
                state.fov_dirty = false;
                vm.set_cam_fov(cam, pose.fov_deg);
            }

            vm.set_cam_coord(cam, pose.pos_vec3(), true);
            vm.set_cam_rot(cam, pose.rot_vec3(), ROT_ORDER_YXZ, true);
        }
        FreeCamAction::Deactivate => {
            let cam = state.active_cam.unwrap_or(-1);
            let (ped, veh) = (state.frozen_ped, state.frozen_vehicle);
            cleanup_cam_and_entities(vm, cam, ped, veh);
            state.on_deactivated();
            show_freecam_toast("Free-Cam off", Tone::Value);
            tracing::info!("freecam: deactivated cleanly");
        }
    }
}

/// Releases Free-Cam input ownership on host shutdown (when script ticks no longer run).
pub fn shutdown_cleanup(state: &mut FreeCamState) {
    gameinput::set_freecam_active(false);
    state.on_deactivated();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn len(a: [f32; 3]) -> f32 {
        dot(a, a).sqrt()
    }

    #[test]
    fn rage_yxz_camera_basis_is_orthonormal_and_matches_cardinal_directions() {
        // Zero rotation: right=+X, forward=+Y, up=+Z.
        let b0 = camera_basis(0.0, 0.0, 0.0);
        assert!((b0.right[0] - 1.0).abs() < 1e-6 && b0.right[1].abs() < 1e-6 && b0.right[2].abs() < 1e-6);
        assert!(b0.forward[0].abs() < 1e-6 && (b0.forward[1] - 1.0).abs() < 1e-6 && b0.forward[2].abs() < 1e-6);
        assert!(b0.up[0].abs() < 1e-6 && b0.up[1].abs() < 1e-6 && (b0.up[2] - 1.0).abs() < 1e-6);

        // +90° yaw turns left (-X); +45° pitch looks up (+Z).
        let b_yaw = camera_basis(0.0, 0.0, PI / 2.0);
        assert!((b_yaw.forward[0] + 1.0).abs() < 1e-5 && b_yaw.forward[1].abs() < 1e-5);

        let b_pitch = camera_basis(PI / 4.0, 0.0, 0.0);
        assert!((b_pitch.forward[2] - (PI / 4.0).sin()).abs() < 1e-5);

        // General 3-axis Euler angles must stay strictly orthonormal.
        for &(p, r, y) in &[
            (0.4, 0.3, -1.2),
            (-1.1, -0.7, 2.5),
            (MAX_PITCH_RAD, 0.9, -2.8),
        ] {
            let b = camera_basis(p, r, y);
            assert!((len(b.right) - 1.0).abs() < 1e-5);
            assert!((len(b.forward) - 1.0).abs() < 1e-5);
            assert!((len(b.up) - 1.0).abs() < 1e-5);
            assert!(dot(b.right, b.forward).abs() < 1e-5);
            assert!(dot(b.right, b.up).abs() < 1e-5);
            assert!(dot(b.forward, b.up).abs() < 1e-5);
        }
    }

    #[test]
    fn six_dof_movement_respects_speed_presets_and_shift_alt_modifiers() {
        let mut pose = FreeCamPose::new([0.0, 0.0, 10.0], [0.0, 0.0, 0.0], 50.0);
        let dt = 0.05;

        // Forward (W) at 1.0x moves +Y by BASE_MOVE_SPEED_MPS * dt.
        step_pose(
            &mut pose,
            FreeCamInput {
                forward: 1.0,
                ..Default::default()
            },
            dt,
            WorldFreeCamSpeed::Normal.multiplier(),
            false,
        );
        assert!((pose.pos[1] - BASE_MOVE_SPEED_MPS * dt).abs() < 1e-4);
        assert!(pose.pos[0].abs() < 1e-5 && (pose.pos[2] - 10.0).abs() < 1e-5);

        // Shift (3x) + Fast preset (2.0x) strafing right (+X).
        let start_x = pose.pos[0];
        step_pose(
            &mut pose,
            FreeCamInput {
                right: 1.0,
                fast: true,
                ..Default::default()
            },
            dt,
            WorldFreeCamSpeed::Fast.multiplier(),
            false,
        );
        let expected_dx = BASE_MOVE_SPEED_MPS * 2.0 * FAST_MULTIPLIER * dt;
        assert!((pose.pos[0] - start_x - expected_dx).abs() < 1e-4);

        // Alt (0.25x) moving straight up (Space) moves +Z.
        let start_z = pose.pos[2];
        step_pose(
            &mut pose,
            FreeCamInput {
                up: 1.0,
                slow: true,
                ..Default::default()
            },
            dt,
            WorldFreeCamSpeed::Normal.multiplier(),
            false,
        );
        let expected_dz = BASE_MOVE_SPEED_MPS * SLOW_MULTIPLIER * dt;
        assert!((pose.pos[2] - start_z - expected_dz).abs() < 1e-4);

        // Diagonal W+D is normalized so speed does not exceed 1x.
        let mut diag = FreeCamPose::new([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 50.0);
        step_pose(
            &mut diag,
            FreeCamInput {
                forward: 1.0,
                right: 1.0,
                ..Default::default()
            },
            dt,
            1.0,
            false,
        );
        assert!((len(diag.pos) - BASE_MOVE_SPEED_MPS * dt).abs() < 1e-4);
    }

    #[test]
    fn pitch_clamps_to_89_degrees_and_roll_resets_with_r() {
        let mut pose = FreeCamPose::new([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 50.0);

        // Large upward pitch + mouse up clamps cleanly to +MAX_PITCH_RAD.
        for _ in 0..40 {
            step_pose(
                &mut pose,
                FreeCamInput {
                    look_pitch: 1.0,
                    mouse_dy: -500,
                    ..Default::default()
                },
                0.05,
                1.0,
                false,
            );
        }
        assert!((pose.pitch - MAX_PITCH_RAD).abs() < 1e-6);

        // Large downward pitch clamps cleanly to -MAX_PITCH_RAD.
        for _ in 0..80 {
            step_pose(
                &mut pose,
                FreeCamInput {
                    look_pitch: -1.0,
                    mouse_dy: 500,
                    ..Default::default()
                },
                0.05,
                1.0,
                false,
            );
        }
        assert!((pose.pitch + MAX_PITCH_RAD).abs() < 1e-6);

        // Mouse right (dx > 0) decreases yaw (turns right / CW).
        let yaw_before = pose.yaw;
        step_pose(
            &mut pose,
            FreeCamInput {
                mouse_dx: 100,
                ..Default::default()
            },
            0.016,
            1.0,
            false,
        );
        assert!(pose.yaw < yaw_before);

        // Roll right (E) then reset roll (R) returns roll to exact 0.0.
        step_pose(
            &mut pose,
            FreeCamInput {
                roll_dir: 1.0,
                ..Default::default()
            },
            0.1,
            1.0,
            false,
        );
        assert!(pose.roll > 0.05);
        step_pose(
            &mut pose,
            FreeCamInput {
                roll_dir: 1.0,
                reset_roll: true,
                ..Default::default()
            },
            0.05,
            1.0,
            false,
        );
        assert_eq!(pose.roll, 0.0);
    }

    #[test]
    fn freecam_state_transitions_and_verified_camera_hashes() {
        assert_eq!(joaat("DEFAULT_SCRIPTED_CAMERA"), 0x0192_86A9);
        assert_eq!(joaat("DEFAULT_SCRIPTED_FLY_CAMERA"), 0xFFE1_773D);
        assert_eq!(joaat("SCRIPTED_CAMERA"), 0xB224_2A0F);

        let mut st = FreeCamState::new();
        assert!(!st.needs_script_tick());
        assert_eq!(st.next_action(), FreeCamAction::Idle);

        // Enabling transitions Idle -> Activate.
        assert!(st.set_enabled(true));
        assert!(st.needs_script_tick());
        assert_eq!(st.next_action(), FreeCamAction::Activate);

        // After activation with handle 0 (valid `>= 0` handle!), transitions to Update.
        let pose = FreeCamPose::new([10.0, 20.0, 30.0], [0.1, 0.0, 1.0], 64.0);
        st.on_activated(0, pose, Some(Entity { lo: 1, hi: 2 }), None, Instant::now());
        assert_eq!(st.next_action(), FreeCamAction::Update);
        assert_eq!(st.fov, WorldFreeCamFov::Fov65);

        // Explicit FOV preset marks dirty and updates preset.
        st.set_fov(WorldFreeCamFov::Fov80);
        assert!(st.fov_dirty);
        assert_eq!(st.fov, WorldFreeCamFov::Fov80);

        // Toggling Off schedules Deactivate while camera handle is still alive.
        assert!(st.set_enabled(false));
        assert!(st.needs_script_tick());
        assert_eq!(st.next_action(), FreeCamAction::Deactivate);

        // Deactivation returns state to zero-overhead Idle.
        st.on_deactivated();
        assert!(!st.needs_script_tick());
        assert_eq!(st.next_action(), FreeCamAction::Idle);
        assert!(st.active_cam.is_none());
        assert!(st.frozen_ped.is_none());
    }
}
