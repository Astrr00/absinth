//! Native Rust Script-VM bridge and non-blocking async entity spawner for
//! retail GTA VI Xbox Series build `1.0.2.1` (`b99f876b74d4a77f...`).
//!
//! Architecture (clean-room Rust implementation informed by public MIT
//! research from `0x000NULL/vicehook` and `modpapi/scripthook-vi`, verified
//! directly against retail `game_scarlett_master.exe` v1.0.2.1):
//! 1. Scans PE `.pdata` (`RUNTIME_FUNCTION`) in `.text` to bind all ~6,820
//!    native handlers by their 64-bit native ID without hardcoded native RVAs.
//! 2. Locates the engine's GC strong-handle helpers (`pin` / `unpin`) via
//!    unique byte-pattern scans across executable sections.
//! 3. Hooks `PLAYER_PED_ID` entry via `larp_loader::callhook::hook_entry` with
//!    a verified 7-byte prologue and an `AtomicBool` re-entrancy guard.
//! 4. Elects a single persistent game script thread (`GET_FRAME_COUNT` +
//!    `GET_ID_OF_THIS_THREAD`) so entity flags belong to one stable script.
//! 5. Runs a non-blocking per-frame async entity spawner with a sweeper that
//!    unpins finished tasks safely without ever leaking or unpinning early.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_loader::callhook::{self, Regs};

const MEM_COMMIT: u32 = 0x1000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_GUARD: u32 = 0x100;

#[repr(C)]
struct MemoryBasicInformation {
    base_address: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    partition_id: u16,
    _pad0: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    type_: u32,
    _pad1: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(
        lp_address: *const c_void,
        lp_buffer: *mut MemoryBasicInformation,
        dw_length: usize,
    ) -> usize;
}

/// Retail `GTA6.Xbox.v1.0.2.1` (`game_scarlett_master.exe`) BLAKE3 hash.
pub const RETAIL_BUILD_HASH: &str =
    "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// Verified 7-byte position-independent prologue of `PLAYER_PED_ID` (`0x4504480`):
/// `push rsi; push rdi; push rbx; sub rsp, 0x30`.
const PLAYER_PED_ID_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30];

/// Verified 64-bit native IDs (all verified against retail `1.0.2.1`).
#[allow(dead_code)]
pub mod natives {
    pub const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
    pub const GET_FRAME_COUNT: u64 = 0x030E_FF3E_8820_56A7;
    pub const GET_ID_OF_THIS_THREAD: u64 = 0x9410_969F_AAAD_A3CB;

    pub const VI_CREATE_PED_ASYNC: u64 = 0x84FA_C91E_D5FE_7B56;
    pub const VI_CREATE_VEHICLE_ASYNC: u64 = 0xE964_9529_58DE_F7B3;

    pub const DOES_ENTITY_EXIST: u64 = 0xD1F0_E988_2BD4_2914;
    pub const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
    pub const GET_ENTITY_ROTATION: u64 = 0x3CD3_4B70_1F63_5079;
    pub const GET_ENTITY_HEADING: u64 = 0x91D0_AAF8_3DCF_226A;
    pub const GET_ENTITY_SPEED: u64 = 0x5ACC_207E_0494_5AEF;
    /// Verified retail 1.0.2.1 (RVA 0x3c0a880): `[Entity(2), relative: bool] -> Vec3(2)`.
    /// With `relative = 0`, returns the entity's world-space velocity vector.
    pub const GET_ENTITY_SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;
    pub const GET_ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;

    pub const SET_ENTITY_COORDS_NO_OFFSET: u64 = 0x53E2_5C7A_DC65_CCAE;
    pub const SET_ENTITY_ROTATION: u64 = 0x0121_BBE1_6337_CEB2;
    pub const SET_ENTITY_HEADING: u64 = 0xBA3B_9AE4_30D4_63F9;
    /// Verified retail 1.0.2.1 (RVA 0x3c14f10): `[Entity(2), Vec3(2)] -> void`.
    pub const SET_ENTITY_VELOCITY: u64 = 0x9169_2E90_E366_4484;
    pub const SET_ENTITY_INVINCIBLE: u64 = 0x3BD9_0347_5A3C_78C9;
    pub const FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
    pub const SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6;
    pub const SET_ENTITY_AS_MISSION_ENTITY: u64 = 0xF7D1_A791_23E6_3D77;
    pub const DELETE_ENTITY: u64 = 0x42E6_5B68_B32C_7387;
    pub const DELETE_PED: u64 = 0x066C_9A3A_33F1_0EBF;
    pub const DELETE_VEHICLE: u64 = 0x73B5_8F07_1DF5_6F62;

    pub const IS_PED_IN_ANY_VEHICLE: u64 = 0xE2DA_35F4_6685_4298;
    pub const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
    pub const SET_PED_INTO_VEHICLE: u64 = 0x61E3_F9C2_08A4_F29D;
    pub const TASK_WARP_PED_INTO_VEHICLE: u64 = 0xEE3A_097B_6582_F6EB;
    pub const SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0x9268_240B_6075_56B2;
    pub const SET_PED_CAN_RAGDOLL: u64 = 0xA95A_B1D5_4ED7_C88F;
    pub const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834C_DF67_555C_B075;
    pub const IS_PED_DEAD_OR_DYING: u64 = 0x7736_AFC7_CCE8_2124;
    pub const IS_PED_RUNNING: u64 = 0xE890_D75D_3AD7_9003;
    pub const IS_PED_SPRINTING: u64 = 0xD3F0_3E97_A81B_A832;
    pub const IS_PED_SWIMMING: u64 = 0xED6A_4B3D_621C_D89C;

    pub const SET_VEHICLE_ENGINE_ON: u64 = 0x3465_D187_49B3_05EB;
    pub const SET_VEHICLE_DOORS_LOCKED: u64 = 0xF8A2_AA26_6908_7595;
    /// Verified retail 1.0.2.1 (RVA 0x4a93c10): `[Entity(2), mode: i32 (0..=2)] -> void`.
    pub const SET_VEHICLE_LIGHTS: u64 = 0x6AD3_5182_9D60_F5F1;
    /// Verified retail 1.0.2.1 (RVA 0x4a93b50): `[Entity(2), keep: bool] -> void`.
    pub const SET_VEHICLE_KEEP_ENGINE_ON_WHEN_ABANDONED: u64 = 0x17C5_DC7C_EAB6_4580;
    /// Verified retail 1.0.2.1 (RVA 0x4a93300 -> 0x4a9d780 -> 0x1d1b1c0): `[Entity(2)] -> void`.
    /// Internally resets deformation/damage and restores vehicle integrity.
    pub const SET_VEHICLE_FIXED: u64 = 0x562E_51A9_867E_ED7D;
    /// Verified retail 1.0.2.1 (RVA 0x4a92aa0 -> 0x5e8b700): `[Entity(2), dirt: f32 (0.0..=1.0)] -> void`.
    pub const SET_VEHICLE_DIRT_LEVEL: u64 = 0x116E_A2F5_8A73_CB9F;
    /// Verified retail 1.0.2.1 (RVA 0x4a93100 -> 0x4a9d900 -> 0x5b3b140): `[Entity(2), health: f32 (0.0..=1.0)] -> void`.
    pub const SET_VEHICLE_ENGINE_HEALTH: u64 = 0x74B9_AB10_7423_A466;
    /// Verified retail 1.0.2.1 (RVA 0x4a91fd0 -> 0x4a9ee20 -> 0x5b3b140): `[Entity(2), health: f32 (0.0..=1.0)] -> void`.
    pub const SET_VEHICLE_BODY_HEALTH: u64 = 0x0D73_985F_AA33_551B;
    /// Verified retail 1.0.2.1 (RVA 0x4a94170 -> 0x4a9ca40 -> 0x5b3b140): `[Entity(2), health: f32 (0.0..=1.0)] -> void`.
    pub const SET_VEHICLE_PETROL_TANK_HEALTH: u64 = 0x1C41_36B3_954D_6E71;
    /// Verified retail 1.0.2.1 (RVA 0x4a94da0 -> 0x58f61c0): `[Entity(2), undriveable: bool] -> void`.
    pub const SET_VEHICLE_UNDRIVEABLE: u64 = 0x8EC5_D56B_9177_B454;
    /// Verified retail 1.0.2.1 (RVA 0x3c18590 -> 0x3c216e0): `[Entity(2), amount: f32] -> void`.
    pub const WASH_DECALS_FROM_VEHICLE: u64 = 0x4DBA_312A_4981_EA48;

    /// Verified retail 1.0.2.1 (RVA 0x3e83400 -> 0x3eb8530): `[Entity(2) (PLAYER_PED_ID)] -> void`.
    /// Takes the 16-byte player ped `Entity`, not an integer `Player` index.
    pub const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D73_8559_B1B4_6693;
    /// Verified retail 1.0.2.1 (RVA 0x3e885a0 -> 0x053c100): `[Entity(2) (PLAYER_PED_ID)] -> i32`.
    pub const GET_PLAYER_WANTED_LEVEL: u64 = 0xF674_0262_543A_CD06;

    /// Verified retail 1.0.2.1 waypoint, collision streaming, and ground-probe natives:
    /// - `IS_WAYPOINT_ACTIVE` (RVA 0x44c0de0 -> 0x0d8a740): `[] -> bool`
    /// - `GET_WAYPOINT_COORDS` (RVA 0x44be440 -> 0x44f6450 -> 0x22adab0): `[] -> Vec3(2)`
    /// - `REQUEST_COLLISION_AT_COORD` (RVA 0x4469e80 -> 0x446bd00): `[Vec3(2)] -> void`
    /// - `HAS_COLLISION_LOADED_AROUND_ENTITY` (RVA 0x3c0ce60 -> 0x2084750): `[Entity(2)] -> bool`
    /// - `GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD` (RVA 0x3e85910 -> 0x19afe80 -> 0x0039840):
    ///   `[Vec3(2), out_z: *mut f32, out_normal: *mut Vec3] -> bool`
    pub const IS_WAYPOINT_ACTIVE: u64 = 0x3954_A11B_DFD4_E440;
    pub const GET_WAYPOINT_COORDS: u64 = 0x3C08_78C4_D64C_F2F8;
    pub const REQUEST_COLLISION_AT_COORD: u64 = 0x9D5F_CC36_F5C8_DF0E;
    pub const HAS_COLLISION_LOADED_AROUND_ENTITY: u64 = 0xAD46_30A3_414E_9FF6;
    pub const GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD: u64 = 0x9CE6_1954_D5D6_3565;

    /// Verified retail 1.0.2.1 MAP/HUD minimap blip natives:
    /// - `BLIP_ADD_FOR_COORDS` (RVA 0x44bbfe0): `[style_hash: u32, Vec3(2)] -> i32`
    /// - `BLIP_ADD_FOR_ENTITY` (RVA 0x44bc040): `[style: u32, Entity(2), slot: u32, bone: i32, off: Vec3(2), flag: bool] -> i32`
    /// - `BLIP_ADD_MODIFIER` (RVA 0x44bc2f0): `[blip: i32, modifier_hash: u32] -> bool`
    /// - `DOES_BLIP_EXIST` (RVA 0x44bdb20): `[blip: i32] -> bool`
    /// - `REMOVE_BLIP` (RVA 0x44c2080): `[&mut blip as *mut i32 as u64] -> void` (writes 0 to `*blip`)
    /// - `SET_BLIP_COORDS` (RVA 0x44c28c0): `[blip: i32, Vec3(2)] -> bool`
    /// - `SET_BLIP_SCALE` (RVA 0x44bce30): `[blip: i32, scale: f32] -> bool`
    /// - `SET_BLIP_SPRITE` (RVA 0x44c29c0): `[blip: i32, sprite_hash: u32, flag: bool] -> void`
    pub const BLIP_ADD_FOR_COORDS: u64 = 0x0969_2FFD_AAB2_62AC;
    pub const BLIP_ADD_FOR_ENTITY: u64 = 0x2591_839E_DC08_B3D0;
    pub const BLIP_ADD_MODIFIER: u64 = 0x40E9_21D0_99D2_C9B5;
    pub const DOES_BLIP_EXIST: u64 = 0xBF7F_4C4E_327D_05E8;
    pub const REMOVE_BLIP: u64 = 0xB855_5AB5_0D3C_3625;
    pub const SET_BLIP_COORDS: u64 = 0x1DC2_B631_B009_8B0A;
    pub const SET_BLIP_SCALE: u64 = 0x84D0_5DA8_2C78_BBE9;
    pub const SET_BLIP_SPRITE: u64 = 0xF812_ADA3_8B08_B2CD;

    pub const REQUEST_MODEL: u64 = 0x9DB9_03CF_05D7_01C5;
    pub const HAS_MODEL_LOADED: u64 = 0x622A_2E49_ED7C_4747;
    pub const SET_MODEL_AS_NO_LONGER_NEEDED: u64 = 0xD742_B065_B526_9106;
    pub const IS_MODEL_VALID: u64 = 0xF848_F103_C6D3_7271;

    pub const GET_CLOCK_HOURS: u64 = 0x3D4E_6E66_37D3_0DF7;
    pub const GET_CLOCK_MINUTES: u64 = 0x47DC_2440_B1E9_DDCE;
    pub const GET_CLOCK_SECONDS: u64 = 0x9D4A_0F7F_49EF_E541;
    pub const SET_CLOCK_TIME: u64 = 0x04D2_1127_C5AD_3A60;
    /// Verified retail 1.0.2.1 (RVA 0x3cd53c0 -> 0x3ce0480 -> 0x29974e0): `[paused: bool] -> void` (1 cell).
    pub const PAUSE_CLOCK: u64 = 0x6D40_C881_B2E5_A6F3;
    pub const GET_PREV_WEATHER_TYPE_HASH_NAME: u64 = 0x4358_CD16_B414_BD51;
    pub const GET_NEXT_WEATHER_TYPE_HASH_NAME: u64 = 0x09D5_557C_AEFD_E2C9;
    /// Verified retail 1.0.2.1 (RVA 0x3e92010 -> 0x3e95200 -> 0x2370db0):
    /// `[prev_hash: u32, next_hash: u32, interp: f32, p3: bool] -> void`.
    pub const SET_CURR_WEATHER_STATE: u64 = 0x5E21_92A2_05C1_C357;
    /// Verified retail 1.0.2.1 (RVA 0x3e920d0 -> 0x3e950f0 -> 0x1cd5210 / 0x2371e60):
    /// `[hash: u32, now: bool, persist: bool, overtime: bool, trans_sec: f32, freeze: bool, p6: bool] -> void`.
    pub const SET_WEATHER_TYPE: u64 = 0x01F6_A4A5_A6E8_B0E5;
    /// Verified retail 1.0.2.1 (RVA 0x3e83470 -> 0x3eb8510 -> 0x2370c10): `[] -> void`.
    pub const CLEAR_WEATHER_TYPE_PERSIST: u64 = 0xECE1_B516_27A2_01A3;
    /// Verified retail 1.0.2.1 (RVA 0x3e830b0 -> 0x3eb87d0 -> 0x2372030): `[] -> void`.
    pub const CLEAR_OVERRIDE_WEATHER: u64 = 0x9001_C33C_7F5C_670E;
    /// Verified retail 1.0.2.1 (RVA 0x3e91fc0 -> 0x3e95250 -> 0x23721a0): `[frozen: bool] -> void`.
    pub const SET_WEATHER_TYPE_FROZEN: u64 = 0x247E_EB50_28B5_3208;

    /// Verified retail 1.0.2.1 camera natives (machine-level ABI verified directly
    /// in `game_scarlett_master.exe` v1.0.2.1):
    /// - `Cam` handles are 1-cell `i32` (`>= 0` valid; `-1` invalid).
    /// - Camera rotations use **radians** (`EULER_YXZ`, `rot_order = 2`, `(pitch, roll, yaw)`),
    ///   confirmed in `MatrixToEuler` (`0x141B4F1D0`) and `EulerToMatrix` (`0x141B3AEA0`).
    /// - Camera FOV uses **degrees** clamped to `[1.0, 130.0]` (`SET_CAM_FOV_inner` `0x145DAD420`).
    /// - `GET_GAMEPLAY_CAM_COORD` (RVA `0x3cd1e40` -> `0x145DAD6B0`): `[] -> Vec3(2)`
    /// - `GET_GAMEPLAY_CAM_ROT` (RVA `0x3cd1fc0` -> `0x143CE1FF0`): `[rot_order: i32] -> Vec3(2)` (radians)
    /// - `GET_GAMEPLAY_CAM_FOV` (RVA `0x3cd1ea0` -> `0x143CE2080`): `[] -> f32` (degrees)
    /// - `GET_FINAL_RENDERED_CAM_COORD` (RVA `0x3cd2f10`): `[] -> Vec3(2)`
    /// - `GET_FINAL_RENDERED_CAM_ROT` (RVA `0x3cd3090`): `[rot_order: i32] -> Vec3(2)` (radians)
    /// - `GET_FINAL_RENDERED_CAM_FOV` (RVA `0x3cd2fd0`): `[] -> f32` (degrees)
    /// - `CREATE_CAMERA` (RVA `0x3ccfe80` -> `0x145A73360`): `[cam_hash: u32, active: bool] -> i32`
    /// - `CREATE_CAMERA_WITH_PARAMS` (RVA `0x3ccfee0` -> `0x143CE9850`):
    ///   `[cam_hash: u32, pos: Vec3(2), rot_rad: Vec3(2), fov_deg: f32, active: bool, rot_order: i32] -> i32` (8 cells)
    /// - `SET_CAM_COORD` (RVA `0x3cd6540` -> `0x145DAD4B0`): `[cam: i32, pos: Vec3(2), snap: bool] -> void` (4 cells)
    /// - `SET_CAM_ROT` (RVA `0x3cd67e0` -> `0x145BD74D0`): `[cam: i32, rot_rad: Vec3(2), rot_order: i32, snap: bool] -> void` (5 cells)
    /// - `SET_CAM_FOV` (RVA `0x3cd6640` -> `0x145DAD420`): `[cam: i32, fov_deg: f32] -> void` (2 cells)
    /// - `SET_CAM_ACTIVE` (RVA `0x3cd64a0` -> `0x143CDEA40`): `[cam: i32, active: bool] -> void` (2 cells)
    /// - `RENDER_SCRIPT_CAMS` (RVA `0x3cd5ee0` -> `0x145B7EB50`):
    ///   `[render: bool, ease: bool, ease_time_ms: i32, p3: bool, p4: bool, p5: i32] -> void` (6 cells)
    /// - `DESTROY_CAM` (RVA `0x3cd00e0` -> `0x145DAD780`): `[cam: i32, bScriptHostCam: bool] -> void` (2 cells)
    /// - `DOES_CAM_EXIST` (RVA `0x3cd0250` -> `0x143CE3B70`): `[cam: i32] -> bool` (1 cell)
    pub const GET_GAMEPLAY_CAM_COORD: u64 = 0xF467_A691_A6AC_DFDF;
    pub const GET_GAMEPLAY_CAM_ROT: u64 = 0xA7D6_A859_FDAD_2D4A;
    pub const GET_GAMEPLAY_CAM_FOV: u64 = 0x3113_91AF_0956_91A5;
    pub const GET_FINAL_RENDERED_CAM_COORD: u64 = 0x13D4_BE90_ACAD_1FDA;
    pub const GET_FINAL_RENDERED_CAM_ROT: u64 = 0x7A22_D935_9FD9_7A42;
    pub const GET_FINAL_RENDERED_CAM_FOV: u64 = 0xE1AF_7095_FB50_8868;
    pub const CREATE_CAMERA: u64 = 0x15B9_93B9_A832_0786;
    pub const CREATE_CAMERA_WITH_PARAMS: u64 = 0xD81D_29F4_6746_6460;
    pub const SET_CAM_COORD: u64 = 0x611B_6219_0611_82BE;
    pub const SET_CAM_ROT: u64 = 0xF528_78E6_9C20_597E;
    pub const SET_CAM_FOV: u64 = 0x7726_2BD6_D899_91A6;
    pub const SET_CAM_ACTIVE: u64 = 0x9EC7_FF37_78D6_A435;
    pub const RENDER_SCRIPT_CAMS: u64 = 0x1B6B_D1B0_CCD7_EE98;
    pub const DESTROY_CAM: u64 = 0x2802_AEBA_B198_1F49;
    pub const DOES_CAM_EXIST: u64 = 0x89B0_28FB_EAC5_2BA8;
}

/// Record hashes (+0x10 inside 136-byte program type records) for async create tasks.
const PED_TASK_HASH: u64 = 0x50C4_00F3_3D4A_0D55;
const VEHICLE_TASK_HASH: u64 = 0xB160_382E_3F59_FF92;

/// Unique executable-section byte patterns for the GC strong-handle helpers.
const PIN_PATTERN: &[Option<u8>] = &[
    Some(0x41), Some(0x57), Some(0x41), Some(0x56), Some(0x41), Some(0x54), Some(0x56),
    Some(0x57), Some(0x53), Some(0x48), Some(0x83), Some(0xEC), Some(0x38), Some(0x48),
    Some(0x89), Some(0xD7), Some(0x8B), Some(0x05), None, None, None, None,
];
const UNPIN_PATTERN: &[Option<u8>] = &[
    Some(0x41), Some(0x57), Some(0x41), Some(0x56), Some(0x41), Some(0x54), Some(0x56),
    Some(0x57), Some(0x53), Some(0x48), Some(0x83), Some(0xEC), Some(0x28), Some(0x83),
    Some(0x39), Some(0x00), Some(0x48), Some(0x89), Some(0xCE),
];

/// GTA VI 16-byte entity reference (2 u64 native cells).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Entity {
    pub lo: u64,
    pub hi: u64,
}

impl Entity {
    pub const INVALID: Self = Self { lo: 0, hi: 0 };

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.lo != 0 || self.hi != 0
    }
}

/// GTA VI 16-byte native vector (`x, y, z, pad`, 2 u64 cells).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub pad: f32,
}

impl Vec3 {
    #[allow(dead_code)]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z, pad: 0.0 }
    }

    pub const fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub const fn from_array(v: [f32; 3]) -> Self {
        Self { x: v[0], y: v[1], z: v[2], pad: 0.0 }
    }

    fn to_cells(self) -> [u64; 2] {
        let mut out = [0u64; 2];
        // SAFETY: Vec3 is 16 bytes, [u64; 2] is 16 bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw const self).cast::<u8>(),
                out.as_mut_ptr().cast::<u8>(),
                16,
            );
        }
        out
    }

    fn from_cells(cells: [u64; 2]) -> Self {
        let mut out = Self::default();
        // SAFETY: 16 bytes into 16-byte repr(C) Vec3.
        unsafe {
            std::ptr::copy_nonoverlapping(
                cells.as_ptr().cast::<u8>(),
                (&raw mut out).cast::<u8>(),
                16,
            );
        }
        out
    }
}

#[repr(C)]
pub struct NativeContext {
    pub args: *const u64,
    pub ret: *mut u64,
    pub argc: i32,
    pub retc: i32,
}

type NativeHandler = unsafe extern "C" fn(*mut NativeContext);
type PinFn = unsafe extern "C" fn(*mut [u64; 4], *mut c_void);
type UnpinFn = unsafe extern "C" fn(*mut [u64; 4]);
type TickCallback = fn(&ScriptVm);

/// Elects one persistent game script thread (calls `PLAYER_PED_ID` on the most
/// frames over a 60-frame window) and re-elects if that thread goes quiet for
/// 90 frames.
#[derive(Debug, Default)]
pub struct ThreadElector {
    last_frame: i64,
    elect_start: i64,
    chosen: i64,
    chosen_seen: i64,
    seen: Vec<(i64, i64, i64)>, // (thread_id, frame_count, last_frame)
}

impl ThreadElector {
    const ELECT_FRAMES: i64 = 60;
    const LOST_FRAMES: i64 = 90;

    pub const fn new() -> Self {
        Self {
            last_frame: -1,
            elect_start: -1,
            chosen: -1,
            chosen_seen: 0,
            seen: Vec::new(),
        }
    }

    /// Returns `true` exactly once per frame on the elected persistent thread.
    pub fn should_tick(&mut self, frame: i64, thread_id: i64) -> bool {
        if frame == self.last_frame || thread_id <= 0 {
            return false;
        }
        if self.chosen >= 0 {
            if thread_id == self.chosen {
                self.chosen_seen = frame;
                self.last_frame = frame;
                return true;
            }
            if frame - self.chosen_seen < Self::LOST_FRAMES {
                return false;
            }
            tracing::info!(old = self.chosen, "co-op vm: elected script thread ended, re-electing");
            self.chosen = -1;
            self.elect_start = -1;
        }
        if self.elect_start < 0 {
            self.elect_start = frame;
            self.seen.clear();
        }
        if let Some(entry) = self.seen.iter_mut().find(|e| e.0 == thread_id) {
            if entry.2 != frame {
                entry.1 += 1;
                entry.2 = frame;
            }
        } else {
            self.seen.push((thread_id, 1, frame));
        }
        if frame - self.elect_start < Self::ELECT_FRAMES || self.seen.is_empty() {
            return false;
        }
        if let Some(&(best_id, frames, _)) = self
            .seen
            .iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
        {
            self.chosen = best_id;
            self.chosen_seen = frame;
            tracing::info!(
                thread = best_id,
                frames,
                candidates = self.seen.len(),
                "co-op vm: elected persistent script thread"
            );
            if best_id == thread_id {
                self.last_frame = frame;
                return true;
            }
        }
        false
    }
}

/// A pinned in-flight GTA VI async entity creation task.
#[derive(Debug)]
pub struct PendingSpawn {
    holder: [u64; 4],
    frames_waited: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnPoll {
    Pending,
    Ready(Entity),
    Failed,
}

/// Non-blocking per-frame async entity spawner + orphan task sweeper.
///
/// Unpinning a still-running task corrupts the script GC heap, so any task
/// whose owner loses interest (or exceeds its timeout) moves into `orphans`
/// and is polled until status `5` before calling `unpin`.
pub struct AsyncSpawner {
    cached_program: u64,
    cached_ped_token: u32,
    cached_veh_token: u32,
    orphans: Vec<[u64; 4]>,
}

impl AsyncSpawner {
    pub const fn new() -> Self {
        Self {
            cached_program: 0,
            cached_ped_token: 0,
            cached_veh_token: 0,
            orphans: Vec::new(),
        }
    }

    pub fn sweep_orphans(&mut self, vm: &ScriptVm) {
        self.orphans.retain_mut(|holder| {
            let handle = holder[0] as u32;
            if handle == 0 {
                return false;
            }
            if let Some(status) = vm.read_task_status(handle)
                && status == 5
            {
                vm.unpin(holder);
                return false;
            }
            true
        });
    }

    pub fn abandon(&mut self, pending: PendingSpawn) {
        if pending.holder[0] as u32 != 0 {
            self.orphans.push(pending.holder);
        }
    }

    pub fn start_ped(
        &mut self,
        vm: &ScriptVm,
        model_key: u64,
        pos: Vec3,
        heading: f32,
    ) -> Option<PendingSpawn> {
        if !vm.can_spawn() || model_key == 0 {
            return None;
        }
        let token = self.token_for(vm, PED_TASK_HASH)?;
        let pos_cells = pos.to_cells();
        let heading_cell = heading.to_bits() as u64;
        let neg_magic = (-15_793_149i32) as u32 as u64;
        let args: [u64; 14] = [
            model_key,
            pos_cells[0],
            pos_cells[1],
            heading_cell,
            1,
            0,
            1,
            0,
            0,
            neg_magic,
            1,
            0,
            0,
            token as u64,
        ];
        let task = vm.call_raw(natives::VI_CREATE_PED_ASYNC, &args)?[0];
        self.pin_task(vm, task)
    }

    pub fn start_vehicle(
        &mut self,
        vm: &ScriptVm,
        model_key: u64,
        pos: Vec3,
        heading: f32,
    ) -> Option<PendingSpawn> {
        if !vm.can_spawn() || model_key == 0 {
            return None;
        }
        let token = self.token_for(vm, VEHICLE_TASK_HASH)?;
        let mut args: [u64; 14] = [0; 14];
        args[0] = model_key;
        args[3] = 0xFFFF_FFFF_0000_0000;
        let pos_cells = pos.to_cells();
        args[4] = pos_cells[0];
        args[5] = pos_cells[1] & 0xFFFF_FFFF; // 12 bytes (x, y, z)
        args[6] = heading.to_bits() as u64;
        args[7] = 0x10100;
        args[10] = 0xBF80_0000_0000_0000; // -1.0f at +0x54
        args[13] = token as u64;
        let task = vm.call_raw(natives::VI_CREATE_VEHICLE_ASYNC, &args)?[0];
        self.pin_task(vm, task)
    }

    fn pin_task(&self, vm: &ScriptVm, task: u64) -> Option<PendingSpawn> {
        if task == 0 || !readable_range(task, 0x40) {
            return None;
        }
        let mut holder = [0u64; 4];
        vm.pin(&mut holder, task as *mut c_void);
        if holder[0] as u32 == 0 {
            return None;
        }
        Some(PendingSpawn { holder, frames_waited: 0 })
    }

    pub fn poll(&mut self, vm: &ScriptVm, pending: &mut PendingSpawn) -> SpawnPoll {
        pending.frames_waited += 1;
        let handle = pending.holder[0] as u32;
        if handle == 0 {
            return SpawnPoll::Failed;
        }
        if let Some(task_ptr) = vm.resolve_strong(handle)
            && readable_range(task_ptr, 64)
        {
            // SAFETY: readability of 64 bytes verified via VirtualQuery above.
            let q = unsafe { *(task_ptr as *const [u64; 8]) };
            let status = ((q[2] >> 16) & 0xFF) as u8;
            if status == 5 {
                vm.unpin(&mut pending.holder);
                pending.holder = [0; 4];
                if q[4] != 0 {
                    return SpawnPoll::Failed;
                }
                let entity = Entity { lo: q[5], hi: q[6] };
                return if entity.is_valid() {
                    SpawnPoll::Ready(entity)
                } else {
                    SpawnPoll::Failed
                };
            }
        }
        if pending.frames_waited >= 300 {
            // Move into orphan sweeper so we never unpin a running task.
            self.orphans.push(pending.holder);
            pending.holder = [0; 4];
            return SpawnPoll::Failed;
        }
        SpawnPoll::Pending
    }

    fn token_for(&mut self, vm: &ScriptVm, type_hash: u64) -> Option<u32> {
        let prog = vm.current_script_program()?;
        if prog != self.cached_program {
            self.cached_program = prog;
            self.cached_ped_token = 0;
            self.cached_veh_token = 0;
        }
        if type_hash == PED_TASK_HASH && self.cached_ped_token != 0 {
            return Some(self.cached_ped_token);
        }
        if type_hash == VEHICLE_TASK_HASH && self.cached_veh_token != 0 {
            return Some(self.cached_veh_token);
        }
        let found = find_program_type_token(prog, type_hash)?;
        if type_hash == PED_TASK_HASH {
            self.cached_ped_token = found;
        } else if type_hash == VEHICLE_TASK_HASH {
            self.cached_veh_token = found;
        }
        Some(found)
    }
}

pub struct ScriptVm {
    base: usize,
    end: usize,
    natives: HashMap<u64, usize>,
    pin_fn: Option<PinFn>,
    unpin_fn: Option<UnpinFn>,
}

// SAFETY: Function pointers inside the mapped immutable game image are thread-safe
// to share; natives are only ever invoked from the hooked script thread.
unsafe impl Send for ScriptVm {}
unsafe impl Sync for ScriptVm {}

static VM: OnceLock<ScriptVm> = OnceLock::new();
static INSTALL_LOCK: Mutex<()> = Mutex::new(());
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static COOP_TICK_CB: OnceLock<TickCallback> = OnceLock::new();
static WORLD_TICK_CB: OnceLock<TickCallback> = OnceLock::new();
static ELECTOR: Mutex<ThreadElector> = Mutex::new(ThreadElector::new());
static TICKING: AtomicBool = AtomicBool::new(false);
static COOP_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORLD_ACTIVE: AtomicBool = AtomicBool::new(false);

fn ensure_installed(blake3_hex: &str, base: usize, size_of_image: usize) -> bool {
    if HOOK_INSTALLED.load(Ordering::Acquire) {
        return true;
    }
    let _guard = INSTALL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if HOOK_INSTALLED.load(Ordering::Acquire) {
        return true;
    }
    if blake3_hex != RETAIL_BUILD_HASH {
        tracing::warn!(hash = blake3_hex, "script vm: unsupported game build (requires retail 1.0.2.1)");
        return false;
    }
    let natives = scan_natives_in_image(base, size_of_image);
    let Some(&player_ped_addr) = natives.get(&natives::PLAYER_PED_ID) else {
        tracing::warn!("script vm: PLAYER_PED_ID native not found in .pdata");
        return false;
    };
    if !natives.contains_key(&natives::GET_FRAME_COUNT)
        || !natives.contains_key(&natives::GET_ID_OF_THIS_THREAD)
    {
        tracing::warn!("script vm: core tick natives missing");
        return false;
    }
    let pin_addr = find_unique_pattern(base, size_of_image, PIN_PATTERN);
    let unpin_addr = find_unique_pattern(base, size_of_image, UNPIN_PATTERN);
    let pin_fn = pin_addr.map(|a| unsafe { std::mem::transmute::<usize, PinFn>(a) });
    let unpin_fn = unpin_addr.map(|a| unsafe { std::mem::transmute::<usize, UnpinFn>(a) });
    tracing::info!(
        natives = natives.len(),
        pin = pin_addr.map(|a| format!("{:#x}", a - base)),
        unpin = unpin_addr.map(|a| format!("{:#x}", a - base)),
        "script vm: bound retail 1.0.2.1 natives and GC helpers"
    );

    let vm = ScriptVm { base, end: base + size_of_image, natives, pin_fn, unpin_fn };
    let _ = VM.set(vm);

    // SAFETY: mapped image before title threads start; exact 7-byte prologue verified.
    match unsafe { callhook::hook_entry(player_ped_addr, &PLAYER_PED_ID_PROLOGUE, player_ped_id_before) } {
        Ok(()) => {
            HOOK_INSTALLED.store(true, Ordering::Release);
            tracing::info!(rva = format!("{:#x}", player_ped_addr - base), "script vm: hooked PLAYER_PED_ID");
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "script vm: failed to hook PLAYER_PED_ID");
            false
        }
    }
}

pub fn install(blake3_hex: &str, base: usize, size_of_image: usize, on_tick: TickCallback) -> bool {
    if !ensure_installed(blake3_hex, base, size_of_image) {
        return false;
    }
    let _ = COOP_TICK_CB.set(on_tick);
    COOP_ACTIVE.store(true, Ordering::Release);
    true
}

/// Registers the runtime World Tools tick subscriber on the shared retail
/// `PLAYER_PED_ID` hook. Starts dormant (`WORLD_ACTIVE = false`) for zero
/// overhead until an override is selected in F10.
pub fn install_world_tools(
    blake3_hex: &str,
    base: usize,
    size_of_image: usize,
    on_tick: TickCallback,
) -> bool {
    if !ensure_installed(blake3_hex, base, size_of_image) {
        return false;
    }
    let _ = WORLD_TICK_CB.set(on_tick);
    true
}

pub fn set_world_tools_active(active: bool) {
    WORLD_ACTIVE.store(active, Ordering::Release);
}

pub fn deactivate() {
    COOP_ACTIVE.store(false, Ordering::Release);
}

pub fn deactivate_world_tools() {
    WORLD_ACTIVE.store(false, Ordering::Release);
}

unsafe extern "C" fn player_ped_id_before(regs: *mut Regs) {
    let coop_on = COOP_ACTIVE.load(Ordering::Acquire);
    let world_on = WORLD_ACTIVE.load(Ordering::Acquire);
    if !coop_on && !world_on {
        return;
    }
    // SAFETY: `regs` is the saved register frame from `callhook::hook_entry`.
    let ctx_ptr = unsafe { (*regs).rcx } as *const NativeContext;
    if ctx_ptr.is_null() {
        return;
    }
    // Skip negative-argc metadata probes.
    // SAFETY: valid NativeContext passed to PLAYER_PED_ID in rcx.
    if unsafe { (*ctx_ptr).argc } < 0 {
        return;
    }
    if TICKING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TICKING.store(false, Ordering::Release);
        }
    }
    let _reset = Reset;

    let Some(vm) = VM.get() else {
        return;
    };
    let frame = vm.get_frame_count() as i64;
    let thread_id = vm.get_this_thread_id() as i64;
    let should = {
        let mut elector = ELECTOR.lock().unwrap_or_else(|e| e.into_inner());
        elector.should_tick(frame, thread_id)
    };
    if should {
        if world_on
            && let Some(&cb) = WORLD_TICK_CB.get()
        {
            cb(vm);
        }
        if coop_on
            && let Some(&cb) = COOP_TICK_CB.get()
        {
            cb(vm);
        }
    }
}

impl ScriptVm {
    pub fn base(&self) -> usize {
        self.base
    }
    pub fn can_spawn(&self) -> bool {
        self.pin_fn.is_some()
            && self.unpin_fn.is_some()
            && self.natives.contains_key(&natives::VI_CREATE_PED_ASYNC)
            && self.natives.contains_key(&natives::VI_CREATE_VEHICLE_ASYNC)
    }

    pub fn call_raw(&self, id: u64, args: &[u64]) -> Option<[u64; 4]> {
        let &addr = self.natives.get(&id)?;
        // SAFETY: bound native handler inside the mapped game image.
        let handler: NativeHandler = unsafe { std::mem::transmute(addr) };
        let mut ret = [0u64; 4];
        let mut ctx = NativeContext {
            args: if args.is_empty() { std::ptr::null() } else { args.as_ptr() },
            ret: ret.as_mut_ptr(),
            argc: args.len() as i32,
            retc: 4,
        };
        // SAFETY: invoked on the elected game script thread with valid NativeContext.
        unsafe { handler(&raw mut ctx) };
        Some(ret)
    }

    fn pin(&self, holder: &mut [u64; 4], obj: *mut c_void) {
        if let Some(f) = self.pin_fn {
            // SAFETY: verified engine strong-handle helper called on script thread.
            unsafe { f(holder as *mut [u64; 4], obj) };
        }
    }

    fn unpin(&self, holder: &mut [u64; 4]) {
        if let Some(f) = self.unpin_fn {
            // SAFETY: verified engine strong-handle release helper called only once task status == 5.
            unsafe { f(holder as *mut [u64; 4]) };
        }
    }

    fn in_game(&self, addr: u64) -> bool {
        let a = addr as usize;
        a >= self.base && a < self.end
    }

    fn game_tls_block(&self) -> Option<u64> {
        let slot = larp_loader::title_tls_index()? as u64;
        let tls_array = read_gs_tls_array();
        if tls_array == 0 {
            return None;
        }
        let slot_addr = tls_array.checked_add(slot.checked_mul(8)?)?;
        let blk = read_u64(slot_addr)?;
        (blk != 0 && readable_range(blk, 0x1500)).then_some(blk)
    }

    fn current_script_program(&self) -> Option<u64> {
        let blk = self.game_tls_block()?;
        let ctx = read_u64(blk.checked_add(0x1478)?)?;
        if ctx == 0 {
            return None;
        }
        let vt = read_u64(ctx)?;
        if !self.in_game(vt) {
            return None;
        }
        let f4 = read_u64(vt.checked_add(0x20)?)?;
        if !self.in_game(f4) {
            return None;
        }
        // SAFETY: `f4` is inside the game image and takes the script context pointer.
        let get_prog: unsafe extern "C" fn(u64) -> u64 = unsafe { std::mem::transmute(f4 as usize) };
        let prog = unsafe { get_prog(ctx) };
        let count = read_u32(prog.checked_add(0x144)?)?;
        let tab = read_u64(prog.checked_add(0x148)?)?;
        (prog != 0 && count > 0 && readable_range(tab, 24)).then_some(prog)
    }

    fn resolve_strong(&self, handle: u32) -> Option<u64> {
        let blk = self.game_tls_block()?;
        let ctx = read_u64(blk.checked_add(0x1470)?)?;
        if ctx == 0 {
            return None;
        }
        let slots = read_u64(ctx.checked_add(0x1610)?)?;
        let stride = read_u32(ctx.checked_add(0x161C)?)? as u64;
        if slots == 0 || stride == 0 {
            return None;
        }
        let idx = ((handle >> 4) & 0x00FF_FFFF) as u64;
        let val = read_u64(slots.checked_add(idx.checked_mul(stride)?)?)?;
        let ptr = val & 0x00FF_FFFF_FFFF_FFFF;
        (ptr != 0).then_some(ptr)
    }

    fn read_task_status(&self, handle: u32) -> Option<u8> {
        let ptr = self.resolve_strong(handle)?;
        let q2 = read_u64(ptr.checked_add(0x10)?)?;
        Some(((q2 >> 16) & 0xFF) as u8)
    }

    // ---- Typed native wrappers ----

    pub fn get_frame_count(&self) -> i32 {
        self.call_raw(natives::GET_FRAME_COUNT, &[]).map_or(0, |r| r[0] as i32)
    }

    pub fn get_this_thread_id(&self) -> i32 {
        self.call_raw(natives::GET_ID_OF_THIS_THREAD, &[]).map_or(0, |r| r[0] as i32)
    }

    pub fn player_ped_id(&self) -> Entity {
        self.call_raw(natives::PLAYER_PED_ID, &[])
            .map_or(Entity::INVALID, |r| Entity { lo: r[0], hi: r[1] })
    }

    pub fn does_entity_exist(&self, e: Entity) -> bool {
        e.is_valid()
            && self
                .call_raw(natives::DOES_ENTITY_EXIST, &[e.lo, e.hi])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn get_entity_coords(&self, e: Entity) -> Vec3 {
        self.call_raw(natives::GET_ENTITY_COORDS, &[e.lo, e.hi, 1])
            .map_or_else(Vec3::default, |r| Vec3::from_cells([r[0], r[1]]))
    }

    pub fn get_entity_rotation(&self, e: Entity) -> Vec3 {
        self.call_raw(natives::GET_ENTITY_ROTATION, &[e.lo, e.hi, 2])
            .map_or_else(Vec3::default, |r| Vec3::from_cells([r[0], r[1]]))
    }

    pub fn get_entity_heading(&self, e: Entity) -> f32 {
        self.call_raw(natives::GET_ENTITY_HEADING, &[e.lo, e.hi])
            .map_or(0.0, |r| f32::from_bits(r[0] as u32))
    }

    pub fn get_entity_speed(&self, e: Entity) -> f32 {
        self.call_raw(natives::GET_ENTITY_SPEED, &[e.lo, e.hi])
            .map_or(0.0, |r| f32::from_bits(r[0] as u32))
    }

    /// Reads an entity's world-space velocity vector via `GET_ENTITY_SPEED_VECTOR(e, false)`.
    pub fn get_entity_velocity(&self, e: Entity) -> Vec3 {
        self.call_raw(natives::GET_ENTITY_SPEED_VECTOR, &[e.lo, e.hi, 0])
            .map_or_else(Vec3::default, |r| Vec3::from_cells([r[0], r[1]]))
    }

    pub fn get_entity_model(&self, e: Entity) -> u64 {
        self.call_raw(natives::GET_ENTITY_MODEL, &[e.lo, e.hi]).map_or(0, |r| r[0])
    }

    pub fn set_entity_coords_no_offset(&self, e: Entity, pos: Vec3) {
        let p = pos.to_cells();
        let _ = self.call_raw(
            natives::SET_ENTITY_COORDS_NO_OFFSET,
            &[e.lo, e.hi, p[0], p[1], 0, 0, 1, 0],
        );
    }

    pub fn set_entity_rotation(&self, e: Entity, rot: Vec3) {
        let r = rot.to_cells();
        let _ = self.call_raw(natives::SET_ENTITY_ROTATION, &[e.lo, e.hi, r[0], r[1], 2, 1]);
    }

    pub fn set_entity_heading(&self, e: Entity, heading: f32) {
        let _ = self.call_raw(natives::SET_ENTITY_HEADING, &[e.lo, e.hi, heading.to_bits() as u64]);
    }

    /// Sets an entity's world-space linear velocity (`SET_ENTITY_VELOCITY`).
    pub fn set_entity_velocity(&self, e: Entity, vel: Vec3) {
        let v = vel.to_cells();
        let _ = self.call_raw(natives::SET_ENTITY_VELOCITY, &[e.lo, e.hi, v[0], v[1]]);
    }

    pub fn set_entity_invincible(&self, e: Entity, on: bool) {
        let _ = self.call_raw(natives::SET_ENTITY_INVINCIBLE, &[e.lo, e.hi, u64::from(on)]);
    }

    pub fn freeze_entity_position(&self, e: Entity, freeze: bool) {
        let _ = self.call_raw(natives::FREEZE_ENTITY_POSITION, &[e.lo, e.hi, u64::from(freeze)]);
    }

    pub fn set_entity_as_mission_entity(&self, e: Entity) {
        let _ = self.call_raw(natives::SET_ENTITY_AS_MISSION_ENTITY, &[e.lo, e.hi, 1, 1]);
    }

    pub fn delete_ped(&self, ped: &mut Entity) {
        if !ped.is_valid() {
            return;
        }
        self.set_entity_as_mission_entity(*ped);
        let ptr = (ped as *mut Entity) as u64;
        let _ = self.call_raw(natives::DELETE_PED, &[ptr]);
        *ped = Entity::INVALID;
    }

    pub fn delete_vehicle(&self, veh: &mut Entity) {
        if !veh.is_valid() {
            return;
        }
        self.set_entity_as_mission_entity(*veh);
        let ptr = (veh as *mut Entity) as u64;
        let _ = self.call_raw(natives::DELETE_VEHICLE, &[ptr]);
        *veh = Entity::INVALID;
    }

    pub fn is_ped_in_any_vehicle(&self, ped: Entity) -> bool {
        self.call_raw(natives::IS_PED_IN_ANY_VEHICLE, &[ped.lo, ped.hi, 0, 0, 0])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn get_vehicle_ped_is_using(&self, ped: Entity) -> Entity {
        self.call_raw(natives::GET_VEHICLE_PED_IS_USING, &[ped.lo, ped.hi, 0])
            .map_or(Entity::INVALID, |r| Entity { lo: r[0], hi: r[1] })
    }

    pub fn set_ped_into_vehicle(&self, ped: Entity, veh: Entity, seat: i32) {
        let _ = self.call_raw(
            natives::SET_PED_INTO_VEHICLE,
            &[ped.lo, ped.hi, veh.lo, veh.hi, seat as u32 as u64],
        );
    }

    pub fn set_blocking_of_non_temporary_events(&self, ped: Entity, on: bool) {
        let _ = self.call_raw(
            natives::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
            &[ped.lo, ped.hi, u64::from(on)],
        );
    }

    pub fn set_ped_can_ragdoll(&self, ped: Entity, can: bool) {
        let _ = self.call_raw(natives::SET_PED_CAN_RAGDOLL, &[ped.lo, ped.hi, u64::from(can)]);
    }

    pub fn is_ped_dead_or_dying(&self, ped: Entity) -> bool {
        self.call_raw(natives::IS_PED_DEAD_OR_DYING, &[ped.lo, ped.hi, 1])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn is_ped_running(&self, ped: Entity) -> bool {
        self.call_raw(natives::IS_PED_RUNNING, &[ped.lo, ped.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn is_ped_sprinting(&self, ped: Entity) -> bool {
        self.call_raw(natives::IS_PED_SPRINTING, &[ped.lo, ped.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn is_ped_swimming(&self, ped: Entity) -> bool {
        self.call_raw(natives::IS_PED_SWIMMING, &[ped.lo, ped.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn set_vehicle_engine_on(&self, veh: Entity, on: bool) {
        let _ = self.call_raw(natives::SET_VEHICLE_ENGINE_ON, &[veh.lo, veh.hi, u64::from(on), 1, 1]);
    }

    pub fn set_vehicle_doors_locked(&self, veh: Entity, lock_state: i32) {
        let _ = self.call_raw(
            natives::SET_VEHICLE_DOORS_LOCKED,
            &[veh.lo, veh.hi, lock_state as u32 as u64],
        );
    }

    /// Sets vehicle headlights mode (`0` = auto/default, `1` = off, `2` = on).
    pub fn set_vehicle_lights(&self, veh: Entity, mode: i32) {
        let clamped = mode.clamp(0, 2);
        let _ = self.call_raw(
            natives::SET_VEHICLE_LIGHTS,
            &[veh.lo, veh.hi, clamped as u32 as u64],
        );
    }

    pub fn set_vehicle_keep_engine_on(&self, veh: Entity, keep: bool) {
        let _ = self.call_raw(
            natives::SET_VEHICLE_KEEP_ENGINE_ON_WHEN_ABANDONED,
            &[veh.lo, veh.hi, u64::from(keep)],
        );
    }

    /// Fully repairs and washes `veh` using retail `1.0.2.1`-verified natives
    /// (normalized `0.0..=1.0` health and dirt ranges).
    pub fn repair_and_clean_vehicle(&self, veh: Entity) {
        if !veh.is_valid() {
            return;
        }
        let one = 1.0f32.to_bits() as u64;
        let zero = 0.0f32.to_bits() as u64;
        let _ = self.call_raw(natives::SET_VEHICLE_FIXED, &[veh.lo, veh.hi]);
        let _ = self.call_raw(natives::SET_VEHICLE_ENGINE_HEALTH, &[veh.lo, veh.hi, one]);
        let _ = self.call_raw(natives::SET_VEHICLE_BODY_HEALTH, &[veh.lo, veh.hi, one]);
        let _ = self.call_raw(natives::SET_VEHICLE_PETROL_TANK_HEALTH, &[veh.lo, veh.hi, one]);
        let _ = self.call_raw(natives::SET_VEHICLE_UNDRIVEABLE, &[veh.lo, veh.hi, 0]);
        let _ = self.call_raw(natives::SET_VEHICLE_DIRT_LEVEL, &[veh.lo, veh.hi, zero]);
        let _ = self.call_raw(natives::WASH_DECALS_FROM_VEHICLE, &[veh.lo, veh.hi, one]);
    }

    /// Clears the local player's wanted level (`CLEAR_PLAYER_WANTED_LEVEL` takes
    /// the 16-byte `PLAYER_PED_ID()` `Entity` on retail `1.0.2.1`).
    pub fn clear_player_wanted_level(&self, ped: Entity) {
        if !ped.is_valid() {
            return;
        }
        let _ = self.call_raw(natives::CLEAR_PLAYER_WANTED_LEVEL, &[ped.lo, ped.hi]);
    }

    #[allow(dead_code)]
    pub fn get_player_wanted_level(&self, ped: Entity) -> i32 {
        if !ped.is_valid() {
            return 0;
        }
        self.call_raw(natives::GET_PLAYER_WANTED_LEVEL, &[ped.lo, ped.hi])
            .map_or(0, |r| r[0] as i32)
    }

    pub fn is_waypoint_active(&self) -> bool {
        self.call_raw(natives::IS_WAYPOINT_ACTIVE, &[])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    /// Returns the active pause-map waypoint coordinates, or `None` if no waypoint is set.
    pub fn get_waypoint_coords(&self) -> Option<Vec3> {
        if !self.is_waypoint_active() {
            return None;
        }
        let r = self.call_raw(natives::GET_WAYPOINT_COORDS, &[])?;
        let pos = Vec3::from_cells([r[0], r[1]]);
        let finite = pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite();
        let non_zero = pos.x != 0.0 || pos.y != 0.0 || pos.z != 0.0;
        (finite && non_zero).then_some(pos)
    }

    pub fn request_collision_at_coord(&self, pos: Vec3) {
        let p = pos.to_cells();
        let _ = self.call_raw(natives::REQUEST_COLLISION_AT_COORD, &[p[0], p[1]]);
    }

    pub fn has_collision_loaded_around_entity(&self, e: Entity) -> bool {
        e.is_valid()
            && self
                .call_raw(natives::HAS_COLLISION_LOADED_AROUND_ENTITY, &[e.lo, e.hi])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    /// Probes ground elevation beneath `pos` via `GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD`.
    /// Caller MUST confirm destination collision is loaded first via
    /// [`Self::has_collision_loaded_around_entity`].
    pub fn get_ground_z_for_3d_coord(&self, pos: Vec3) -> Option<f32> {
        let p = pos.to_cells();
        let mut z = 0.0f32;
        let mut normal = Vec3::default();
        let ok = self
            .call_raw(
                natives::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
                &[p[0], p[1], (&raw mut z) as u64, (&raw mut normal) as u64],
            )
            .is_some_and(|r| (r[0] & 0xFF) != 0);
        (ok && z.is_finite()).then_some(z)
    }

    /// Creates a minimap blip at world coordinates using a retail blip style hash.
    /// Returns `0` if the style hash is unrecognized or the blip cannot be created.
    pub fn blip_add_for_coords(&self, style_hash: u32, pos: Vec3) -> i32 {
        let p = pos.to_cells();
        self.call_raw(natives::BLIP_ADD_FOR_COORDS, &[u64::from(style_hash), p[0], p[1]])
            .map_or(0, |r| r[0] as i32)
    }

    pub fn blip_add_modifier(&self, blip: i32, modifier_hash: u32) -> bool {
        blip != 0
            && self
                .call_raw(natives::BLIP_ADD_MODIFIER, &[blip as u32 as u64, u64::from(modifier_hash)])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn does_blip_exist(&self, blip: i32) -> bool {
        blip != 0
            && self
                .call_raw(natives::DOES_BLIP_EXIST, &[blip as u32 as u64])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn set_blip_coords(&self, blip: i32, pos: Vec3) -> bool {
        if blip == 0 {
            return false;
        }
        let p = pos.to_cells();
        self.call_raw(natives::SET_BLIP_COORDS, &[blip as u32 as u64, p[0], p[1]])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn set_blip_scale(&self, blip: i32, scale: f32) -> bool {
        blip != 0
            && self
                .call_raw(natives::SET_BLIP_SCALE, &[blip as u32 as u64, scale.to_bits() as u64])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    #[allow(dead_code)]
    pub fn set_blip_sprite(&self, blip: i32, sprite_hash: u32, flag: bool) {
        if blip == 0 {
            return;
        }
        let _ = self.call_raw(
            natives::SET_BLIP_SPRITE,
            &[blip as u32 as u64, u64::from(sprite_hash), u64::from(flag)],
        );
    }

    /// Safely removes a minimap blip via `HUD::REMOVE_BLIP(&mut blip)` and zeroes the handle.
    pub fn remove_blip(&self, blip: &mut i32) {
        if *blip == 0 {
            return;
        }
        let ptr = (blip as *mut i32) as u64;
        let _ = self.call_raw(natives::REMOVE_BLIP, &[ptr]);
        *blip = 0;
    }

    // ---- Verified retail 1.0.2.1 camera native wrappers ----

    pub fn get_gameplay_cam_coord(&self) -> Option<Vec3> {
        let pos = self
            .call_raw(natives::GET_GAMEPLAY_CAM_COORD, &[])
            .or_else(|| self.call_raw(natives::GET_FINAL_RENDERED_CAM_COORD, &[]))
            .map(|r| Vec3::from_cells([r[0], r[1]]))?;
        (pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite()).then_some(pos)
    }

    /// Reads the gameplay camera Euler rotation in **radians** (`rot_order = 2` = YXZ).
    pub fn get_gameplay_cam_rot(&self, rot_order: i32) -> Option<Vec3> {
        let arg = rot_order as u32 as u64;
        let rot = self
            .call_raw(natives::GET_GAMEPLAY_CAM_ROT, &[arg])
            .or_else(|| self.call_raw(natives::GET_FINAL_RENDERED_CAM_ROT, &[arg]))
            .map(|r| Vec3::from_cells([r[0], r[1]]))?;
        (rot.x.is_finite() && rot.y.is_finite() && rot.z.is_finite()).then_some(rot)
    }

    /// Reads the gameplay camera vertical FOV in **degrees**.
    pub fn get_gameplay_cam_fov(&self) -> Option<f32> {
        let fov = self
            .call_raw(natives::GET_GAMEPLAY_CAM_FOV, &[])
            .or_else(|| self.call_raw(natives::GET_FINAL_RENDERED_CAM_FOV, &[]))
            .map(|r| f32::from_bits(r[0] as u32))?;
        (fov.is_finite() && (1.0..=130.0).contains(&fov)).then_some(fov)
    }

    /// Creates a scripted camera by metadata hash (`>= 0` on success, `-1` on failure).
    pub fn create_camera(&self, cam_hash: u32, active: bool) -> i32 {
        self.call_raw(
            natives::CREATE_CAMERA,
            &[u64::from(cam_hash), u64::from(active)],
        )
        .map_or(-1, |r| r[0] as i32)
    }

    /// Creates a scripted camera with initial position, rotation (**radians**),
    /// and FOV (**degrees**). Returns `>= 0` on success or `-1` on failure.
    pub fn create_camera_with_params(
        &self,
        cam_hash: u32,
        pos: Vec3,
        rot_rad: Vec3,
        fov_deg: f32,
        active: bool,
        rot_order: i32,
    ) -> i32 {
        let p = pos.to_cells();
        let r = rot_rad.to_cells();
        let fov = fov_deg.clamp(1.0, 130.0).to_bits() as u64;
        self.call_raw(
            natives::CREATE_CAMERA_WITH_PARAMS,
            &[
                u64::from(cam_hash),
                p[0],
                p[1],
                r[0],
                r[1],
                fov,
                u64::from(active),
                rot_order as u32 as u64,
            ],
        )
        .map_or(-1, |ret| ret[0] as i32)
    }

    pub fn set_cam_coord(&self, cam: i32, pos: Vec3, snap: bool) {
        if cam < 0 {
            return;
        }
        let p = pos.to_cells();
        let _ = self.call_raw(
            natives::SET_CAM_COORD,
            &[cam as u32 as u64, p[0], p[1], u64::from(snap)],
        );
    }

    /// Sets camera Euler rotation in **radians** (`rot_order = 2` = YXZ).
    pub fn set_cam_rot(&self, cam: i32, rot_rad: Vec3, rot_order: i32, snap: bool) {
        if cam < 0 {
            return;
        }
        let r = rot_rad.to_cells();
        let _ = self.call_raw(
            natives::SET_CAM_ROT,
            &[
                cam as u32 as u64,
                r[0],
                r[1],
                rot_order as u32 as u64,
                u64::from(snap),
            ],
        );
    }

    /// Sets camera vertical FOV in **degrees** (`1.0..=130.0`).
    pub fn set_cam_fov(&self, cam: i32, fov_deg: f32) {
        if cam < 0 {
            return;
        }
        let fov = fov_deg.clamp(1.0, 130.0).to_bits() as u64;
        let _ = self.call_raw(natives::SET_CAM_FOV, &[cam as u32 as u64, fov]);
    }

    pub fn set_cam_active(&self, cam: i32, active: bool) {
        if cam < 0 {
            return;
        }
        let _ = self.call_raw(
            natives::SET_CAM_ACTIVE,
            &[cam as u32 as u64, u64::from(active)],
        );
    }

    pub fn render_script_cams(
        &self,
        render: bool,
        ease: bool,
        ease_time_ms: i32,
        p3: bool,
        p4: bool,
        p5: i32,
    ) {
        let _ = self.call_raw(
            natives::RENDER_SCRIPT_CAMS,
            &[
                u64::from(render),
                u64::from(ease),
                ease_time_ms as u32 as u64,
                u64::from(p3),
                u64::from(p4),
                p5 as u32 as u64,
            ],
        );
    }

    pub fn does_cam_exist(&self, cam: i32) -> bool {
        cam >= 0
            && self
                .call_raw(natives::DOES_CAM_EXIST, &[cam as u32 as u64])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn destroy_cam(&self, cam: i32, script_host_cam: bool) {
        if cam < 0 {
            return;
        }
        let _ = self.call_raw(
            natives::DESTROY_CAM,
            &[cam as u32 as u64, u64::from(script_host_cam)],
        );
    }

    pub fn request_model(&self, model: u64) {
        let _ = self.call_raw(natives::REQUEST_MODEL, &[model, 0]);
    }

    pub fn has_model_loaded(&self, model: u64) -> bool {
        self.call_raw(natives::HAS_MODEL_LOADED, &[model])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn is_model_valid(&self, model: u64) -> bool {
        model != 0
            && self
                .call_raw(natives::IS_MODEL_VALID, &[model])
                .is_some_and(|r| (r[0] & 0xFF) != 0)
    }

    pub fn set_model_as_no_longer_needed(&self, model: u64) {
        let _ = self.call_raw(natives::SET_MODEL_AS_NO_LONGER_NEEDED, &[model]);
    }

    pub fn get_clock_hms(&self) -> (u8, u8, u8) {
        let h = self.call_raw(natives::GET_CLOCK_HOURS, &[]).map_or(0, |r| (r[0] as u32 % 24) as u8);
        let m = self.call_raw(natives::GET_CLOCK_MINUTES, &[]).map_or(0, |r| (r[0] as u32 % 60) as u8);
        let s = self.call_raw(natives::GET_CLOCK_SECONDS, &[]).map_or(0, |r| (r[0] as u32 % 60) as u8);
        (h, m, s)
    }

    pub fn set_clock_time(&self, h: u8, m: u8, s: u8) {
        let _ = self.call_raw(natives::SET_CLOCK_TIME, &[h as u64, m as u64, s as u64, 0]);
    }

    /// Pauses or resumes the in-game world clock (`CLOCK::PAUSE_CLOCK`, 1-cell ABI).
    pub fn pause_clock(&self, paused: bool) {
        let _ = self.call_raw(natives::PAUSE_CLOCK, &[u64::from(paused)]);
    }

    pub fn get_weather_hashes(&self) -> (u32, u32) {
        let prev = self
            .call_raw(natives::GET_PREV_WEATHER_TYPE_HASH_NAME, &[])
            .map_or(0, |r| r[0] as u32);
        let next = self
            .call_raw(natives::GET_NEXT_WEATHER_TYPE_HASH_NAME, &[])
            .map_or(0, |r| r[0] as u32);
        (prev, next)
    }

    pub fn set_curr_weather_state(&self, prev: u32, next: u32) {
        if prev == 0 || next == 0 {
            return;
        }
        let interp = 1.0f32.to_bits() as u64;
        let _ = self.call_raw(
            natives::SET_CURR_WEATHER_STATE,
            &[prev as u64, next as u64, interp, 0],
        );
    }

    /// Immediately switches to and persists `hash` via verified `SET_WEATHER_TYPE`
    /// (`0x01F6_A4A5_A6E8_B0E5`), optionally freezing weather progression.
    pub fn set_weather_type_now_persist(&self, hash: u32, freeze: bool) {
        if hash == 0 {
            return;
        }
        let trans_sec = 0.0f32.to_bits() as u64;
        let _ = self.call_raw(
            natives::SET_WEATHER_TYPE,
            &[u64::from(hash), 1, 1, 0, trans_sec, u64::from(freeze), 0],
        );
    }

    /// Releases any active persisted/frozen/overridden weather back to the game's
    /// natural weather cycle.
    pub fn clear_weather_override(&self) {
        let _ = self.call_raw(natives::SET_WEATHER_TYPE_FROZEN, &[0]);
        let _ = self.call_raw(natives::CLEAR_WEATHER_TYPE_PERSIST, &[]);
        let _ = self.call_raw(natives::CLEAR_OVERRIDE_WEATHER, &[]);
    }
}

/// Case-insensitive Jenkins One-At-A-Time hash (RAGE `atStringHash`).
pub const fn joaat(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut hash = 0u32;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        let lower = if b >= b'A' && b <= b'Z' { b + 32 } else { b };
        hash = hash.wrapping_add(lower as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

// ---------------------------------------------------------------------------
// Low-level memory, TLS, PE .pdata native scan, and pattern scan helpers
// ---------------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
fn read_gs_tls_array() -> u64 {
    let val: u64;
    // SAFETY: `gs:[0x58]` is the Windows x64 TEB `ThreadLocalStoragePointer`.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) val, options(nostack, readonly, preserves_flags));
    }
    val
}

#[cfg(not(target_arch = "x86_64"))]
fn read_gs_tls_array() -> u64 {
    0
}

fn readable_range(addr: u64, len: usize) -> bool {
    if addr < 0x10000 || len == 0 {
        return false;
    }
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    let mut cur = addr & !0xFFF;
    while cur < end {
        let mut mi = std::mem::MaybeUninit::<MemoryBasicInformation>::zeroed();
        // SAFETY: querying our own process address space.
        let n = unsafe {
            VirtualQuery(
                cur as *const c_void,
                mi.as_mut_ptr(),
                std::mem::size_of::<MemoryBasicInformation>(),
            )
        };
        if n == 0 {
            return false;
        }
        // SAFETY: VirtualQuery succeeded and initialized `mi`.
        let mi = unsafe { mi.assume_init() };
        if mi.state != MEM_COMMIT
            || (mi.protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0
            || (mi.protect & 0xEE) == 0
        {
            return false;
        }
        let next = (mi.base_address as u64).saturating_add(mi.region_size as u64);
        if next <= cur {
            return false;
        }
        cur = next;
    }
    true
}

fn read_u32(addr: u64) -> Option<u32> {
    if !readable_range(addr, 4) {
        return None;
    }
    // SAFETY: range verified committed and readable via VirtualQuery.
    Some(unsafe { (addr as *const u32).read_unaligned() })
}

fn read_u64(addr: u64) -> Option<u64> {
    if !readable_range(addr, 8) {
        return None;
    }
    // SAFETY: range verified committed and readable via VirtualQuery.
    Some(unsafe { (addr as *const u64).read_unaligned() })
}

fn find_program_type_token(prog: u64, type_hash: u64) -> Option<u32> {
    let count = read_u32(prog.checked_add(0x144)?)?.min(64);
    let tab = read_u64(prog.checked_add(0x148)?)?;
    for i in 0..count {
        let entry_addr = tab.checked_add(u64::from(i) * 24)?;
        let module = read_u64(entry_addr)?;
        let base_tok = read_u32(entry_addr.checked_add(16)?)?;
        let end_tok = read_u32(entry_addr.checked_add(20)?)?;
        if module == 0 || end_tok <= base_tok {
            continue;
        }
        let recs = read_u64(module.checked_add(0x30)?)?;
        if recs == 0 {
            continue;
        }
        let total = (end_tok - base_tok).min(65_536);
        let byte_len = (total as usize).checked_mul(136)?;
        if !readable_range(recs, byte_len) {
            continue;
        }
        for k in 0..total {
            let hash_addr = recs + u64::from(k) * 136 + 0x10;
            // SAFETY: entire `[recs..recs + byte_len]` verified readable above.
            let h = unsafe { (hash_addr as *const u64).read_unaligned() };
            if h == type_hash {
                return Some(base_tok + k);
            }
        }
    }
    None
}

/// Scans PE `.pdata` (`RUNTIME_FUNCTION`) in `.text` for native handlers whose
/// prologue has `cmp dword [rcx+0x10], 0` + `js` to a cold `mov r64, imm64` id.
pub fn scan_natives_in_image(base: usize, size_of_image: usize) -> HashMap<u64, usize> {
    let mut out = HashMap::new();
    if size_of_image < 0x200 || !readable_range(base as u64, 0x200) {
        return out;
    }
    // SAFETY: mapped PE image header.
    let img = unsafe { std::slice::from_raw_parts(base as *const u8, size_of_image) };
    let Some(e_lfanew) = img.get(0x3C..0x40).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize) else {
        return out;
    };
    if e_lfanew + 0x108 > img.len() || &img[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return out;
    }
    let nsec = u16::from_le_bytes(img[e_lfanew + 6..e_lfanew + 8].try_into().unwrap()) as usize;
    let opt_sz = u16::from_le_bytes(img[e_lfanew + 20..e_lfanew + 22].try_into().unwrap()) as usize;
    let sec_off = e_lfanew + 24 + opt_sz;
    let dd_off = e_lfanew + 24 + 112;
    let exc_rva = u32::from_le_bytes(img[dd_off + 24..dd_off + 28].try_into().unwrap()) as usize;
    let exc_sz = u32::from_le_bytes(img[dd_off + 28..dd_off + 32].try_into().unwrap()) as usize;

    let mut text_range = None;
    for i in 0..nsec {
        let o = sec_off + i * 40;
        if o + 40 > img.len() {
            break;
        }
        if &img[o..o + 6] == b".text\0" {
            let vsize = u32::from_le_bytes(img[o + 8..o + 12].try_into().unwrap()) as usize;
            let vaddr = u32::from_le_bytes(img[o + 12..o + 16].try_into().unwrap()) as usize;
            text_range = Some((vaddr, vaddr.saturating_add(vsize).min(img.len())));
            break;
        }
    }
    let Some((t0, t1)) = text_range else {
        return out;
    };
    if exc_rva == 0 || exc_rva.saturating_add(exc_sz) > img.len() {
        return out;
    }

    let mut seen: HashMap<u64, u32> = HashMap::new();
    for chunk in img[exc_rva..exc_rva + exc_sz].chunks_exact(12) {
        let beg = u32::from_le_bytes(chunk[0..4].try_into().unwrap()) as usize;
        let end = u32::from_le_bytes(chunk[4..8].try_into().unwrap()) as usize;
        if beg < t0 || end > t1 || end <= beg + 0x10 {
            continue;
        }
        let scan_end = beg + (end - beg).min(0x50);
        let Some(rel_idx) = img[beg..scan_end].windows(4).position(|w| w == [0x83, 0x79, 0x10, 0x00]) else {
            continue;
        };
        let mut tgt: Option<usize> = None;
        let mut k = rel_idx + 4;
        let lim = (rel_idx + 16).min(end - beg - 6);
        while k < lim {
            let b = img[beg + k];
            if b == 0x78 {
                let d = img[beg + k + 1] as i8 as isize;
                tgt = (beg + k + 2).checked_add_signed(d);
                break;
            }
            if b == 0x0F && img[beg + k + 1] == 0x88 {
                let d = i32::from_le_bytes(img[beg + k + 2..beg + k + 6].try_into().unwrap()) as isize;
                tgt = (beg + k + 6).checked_add_signed(d);
                break;
            }
            k += 1;
        }
        let Some(t) = tgt else { continue };
        if t < t0 || t + 24 > t1 {
            continue;
        }
        let cold = &img[t..t + 24];
        for j in 0..14 {
            if (cold[j] == 0x48 || cold[j] == 0x49) && (0xB8..=0xBF).contains(&cold[j + 1]) {
                let id = u64::from_le_bytes(cold[j + 2..j + 10].try_into().unwrap());
                let c = seen.entry(id).or_insert(0);
                *c += 1;
                if *c == 1 {
                    out.insert(id, base + beg);
                } else {
                    out.remove(&id);
                }
                break;
            }
        }
    }
    out
}

fn find_unique_pattern(base: usize, size_of_image: usize, pat: &[Option<u8>]) -> Option<usize> {
    if pat.is_empty() || size_of_image < 0x200 {
        return None;
    }
    // SAFETY: mapped PE image header.
    let img = unsafe { std::slice::from_raw_parts(base as *const u8, size_of_image) };
    let e_lfanew = u32::from_le_bytes(img.get(0x3C..0x40)?.try_into().ok()?) as usize;
    if e_lfanew + 0x108 > img.len() || &img[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return None;
    }
    let nsec = u16::from_le_bytes(img[e_lfanew + 6..e_lfanew + 8].try_into().ok()?) as usize;
    let opt_sz = u16::from_le_bytes(img[e_lfanew + 20..e_lfanew + 22].try_into().ok()?) as usize;
    let sec_off = e_lfanew + 24 + opt_sz;

    let mut found: Option<usize> = None;
    for i in 0..nsec {
        let o = sec_off + i * 40;
        if o + 40 > img.len() {
            break;
        }
        let chars = u32::from_le_bytes(img[o + 36..o + 40].try_into().ok()?);
        if chars & 0x2000_0000 == 0 {
            continue;
        }
        let vsize = u32::from_le_bytes(img[o + 8..o + 12].try_into().ok()?) as usize;
        let vaddr = u32::from_le_bytes(img[o + 12..o + 16].try_into().ok()?) as usize;
        let hi = vaddr.saturating_add(vsize).min(img.len());
        if hi <= vaddr + pat.len() || !readable_range((base + vaddr) as u64, hi - vaddr) {
            continue;
        }
        let sec = &img[vaddr..hi];
        let first = pat[0]?;
        let mut idx = 0usize;
        while idx + pat.len() <= sec.len() {
            if let Some(rel) = memchr::memchr(first, &sec[idx..sec.len() - pat.len() + 1]) {
                let at = idx + rel;
                if pat
                    .iter()
                    .enumerate()
                    .all(|(k, b)| b.is_none_or(|want| sec[at + k] == want))
                {
                    if found.is_some() {
                        return None; // ambiguous
                    }
                    found = Some(base + vaddr + at);
                }
                idx = at + 1;
            } else {
                break;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_elector_picks_most_frequent_thread_and_reelects_on_loss() {
        let mut el = ThreadElector::new();
        for f in 1..=60 {
            // Thread 10 ticks every frame, thread 20 every 3rd frame.
            assert!(!el.should_tick(f, 10));
            if f % 3 == 0 {
                assert!(!el.should_tick(f, 20));
            }
        }
        // Frame 61 finishes election (61 - 1 >= 60): thread 10 wins and ticks once.
        assert!(el.should_tick(61, 10));
        // Duplicate call on same frame is ignored.
        assert!(!el.should_tick(61, 10));
        // Other thread is ignored while thread 10 is alive.
        assert!(!el.should_tick(62, 20));
        assert!(el.should_tick(62, 10));
        // After 90 frames without thread 10, thread 20 triggers re-election and wins.
        for f in 153..=214 {
            let ticked = el.should_tick(f, 20);
            if f < 213 {
                assert!(!ticked);
            } else {
                assert!(ticked);
            }
        }
    }

    #[test]
    fn joaat_matches_retail_blip_style_hashes() {
        assert_eq!(joaat("BLIP_STYLE_ENEMY"), 0x318C_617C);
        assert_eq!(joaat("BLIP_STYLE_PICKUP"), 0xEC97_2124);
        assert_eq!(joaat("BLIP_STYLE_OBJECTIVE"), 0x1857_A152);
        assert_eq!(joaat("BLIP_STYLE_BUDDY"), 0x811F_9939);
        assert_eq!(joaat("BLIP_STYLE_DEBUG_PINK"), 0x9A7F_B0BF);
        assert_eq!(joaat("BLIP_MODIFIER_MP_COLOR_6"), 0x4816_74F4);
        assert_eq!(joaat("BLIP_MODIFIER_ORANGE"), 0x85C5_9C0F);
    }

    #[test]
    fn vec3_cells_roundtrip_preserves_xyz() {
        let v = Vec3::new(123.25, -456.5, 78.75);
        let rt = Vec3::from_cells(v.to_cells());
        assert_eq!(rt.to_array(), [123.25, -456.5, 78.75]);
    }

    #[test]
    fn world_v2_native_ids_are_nonzero_and_unique() {
        let ids = [
            natives::PAUSE_CLOCK,
            natives::IS_WAYPOINT_ACTIVE,
            natives::GET_WAYPOINT_COORDS,
            natives::REQUEST_COLLISION_AT_COORD,
            natives::HAS_COLLISION_LOADED_AROUND_ENTITY,
            natives::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
            natives::SET_VEHICLE_FIXED,
            natives::SET_VEHICLE_DIRT_LEVEL,
            natives::SET_VEHICLE_ENGINE_HEALTH,
            natives::SET_VEHICLE_BODY_HEALTH,
            natives::SET_VEHICLE_PETROL_TANK_HEALTH,
            natives::SET_VEHICLE_UNDRIVEABLE,
            natives::WASH_DECALS_FROM_VEHICLE,
            natives::CLEAR_PLAYER_WANTED_LEVEL,
            natives::GET_PLAYER_WANTED_LEVEL,
            natives::GET_GAMEPLAY_CAM_COORD,
            natives::GET_GAMEPLAY_CAM_ROT,
            natives::GET_GAMEPLAY_CAM_FOV,
            natives::GET_FINAL_RENDERED_CAM_COORD,
            natives::GET_FINAL_RENDERED_CAM_ROT,
            natives::GET_FINAL_RENDERED_CAM_FOV,
            natives::CREATE_CAMERA,
            natives::CREATE_CAMERA_WITH_PARAMS,
            natives::SET_CAM_COORD,
            natives::SET_CAM_ROT,
            natives::SET_CAM_FOV,
            natives::SET_CAM_ACTIVE,
            natives::RENDER_SCRIPT_CAMS,
            natives::DESTROY_CAM,
            natives::DOES_CAM_EXIST,
        ];
        let mut uniq = std::collections::HashSet::new();
        for id in ids {
            assert_ne!(id, 0);
            assert!(uniq.insert(id), "duplicate native id {id:#018x}");
        }
    }

    #[test]
    fn synthetic_pe_scanner_finds_unique_native_and_pattern() {
        let mut pe = vec![0u8; 0x3000];
        let lfanew: usize = 0x80;
        pe[0x3C..0x40].copy_from_slice(&(lfanew as u32).to_le_bytes());
        pe[lfanew..lfanew + 4].copy_from_slice(b"PE\0\0");
        // NumberOfSections = 1, SizeOfOptionalHeader = 0xF0
        pe[lfanew + 6..lfanew + 8].copy_from_slice(&1u16.to_le_bytes());
        pe[lfanew + 20..lfanew + 22].copy_from_slice(&0xF0u16.to_le_bytes());
        // Exception directory (index 3 -> dd_off + 24) at RVA 0x2000, size 24 (2 entries)
        let dd_off = lfanew + 24 + 112;
        pe[dd_off + 24..dd_off + 28].copy_from_slice(&0x2000u32.to_le_bytes());
        pe[dd_off + 28..dd_off + 32].copy_from_slice(&24u32.to_le_bytes());
        // Section 0: ".text\0" at RVA 0x1000, VirtualSize 0x1000, executable (0x2000_0000)
        let sec_off = lfanew + 24 + 0xF0;
        pe[sec_off..sec_off + 6].copy_from_slice(b".text\0");
        pe[sec_off + 8..sec_off + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec_off + 12..sec_off + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        pe[sec_off + 36..sec_off + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());

        // Function 1 at RVA 0x1020..0x1080: cmp dword [rcx+0x10], 0; js +0x10 -> cold mov rax, imm64
        let f1 = 0x1020usize;
        pe[f1..f1 + 4].copy_from_slice(&[0x83, 0x79, 0x10, 0x00]);
        pe[f1 + 4..f1 + 6].copy_from_slice(&[0x78, 0x10]); // target = f1 + 6 + 0x10 = f1 + 0x16
        let cold1 = f1 + 0x16;
        pe[cold1..cold1 + 2].copy_from_slice(&[0x48, 0xB8]); // mov rax, imm64
        pe[cold1 + 2..cold1 + 10].copy_from_slice(&natives::PLAYER_PED_ID.to_le_bytes());
        // Embed a unique test byte pattern at RVA 0x1200
        let pat_rva = 0x1200usize;
        pe[pat_rva..pat_rva + 5].copy_from_slice(&[0xDE, 0xAD, 0x42, 0xBE, 0xEF]);

        // .pdata entry 0 -> Function 1
        pe[0x2000..0x2004].copy_from_slice(&(f1 as u32).to_le_bytes());
        pe[0x2004..0x2008].copy_from_slice(&((f1 + 0x60) as u32).to_le_bytes());

        let base = pe.as_ptr() as usize;
        let map = scan_natives_in_image(base, pe.len());
        assert_eq!(map.get(&natives::PLAYER_PED_ID), Some(&(base + f1)));

        let found = find_unique_pattern(
            base,
            pe.len(),
            &[Some(0xDE), Some(0xAD), None, Some(0xBE), Some(0xEF)],
        );
        assert_eq!(found, Some(base + pat_rva));
    }
}
