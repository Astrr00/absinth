//! Retail `GTA6.Xbox.v1.0.2.1` ABI-verified Co-op Stage-2 native helpers.
//!
//! Every 64-bit native ID and cell-level calling convention below was verified
//! directly by disassembling the handler and its internal callee inside retail
//! `game_scarlett_master.exe` v1.0.2.1 (`b99f876b74d4a77f...`), and invokes the
//! bound handler strictly through [`ScriptVm::call_raw`] on the elected script
//! thread.

use super::protocol::{
    AIM_FLAG_AIMING, AIM_FLAG_RELOADING, AIM_FLAG_SHOOTING, MAX_PASSENGER_SEAT, SEAT_DRIVER,
    SEAT_ON_FOOT,
};
use super::script_vm::{Entity, ScriptVm};

/// Verified retail `1.0.2.1` 64-bit native IDs for Stage-2 Co-op features.
pub mod ids {
    /// `VEHICLE::GET_PED_IN_VEHICLE_SEAT` (RVA `0x4A85110` -> `0x4AAE900`):
    /// `[veh: Entity(2), seat: i32 (-1..=14)] -> Entity(2)`.
    pub const GET_PED_IN_VEHICLE_SEAT: u64 = 0x8F49_AC99_44BF_22DD;

    /// `VEHICLE::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS` (RVA `0x4A84370` -> `0x213C8A0`):
    /// `[veh: Entity(2)] -> i32` (total seat count minus driver).
    pub const GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS: u64 = 0xEA19_D1F9_563A_A0E3;

    /// `VEHICLE::IS_VEHICLE_SEAT_FREE` (RVA `0x4A8A720` -> `0x5E8BB50`):
    /// `[veh: Entity(2), seat: i32] -> bool`.
    #[allow(dead_code)]
    pub const IS_VEHICLE_SEAT_FREE: u64 = 0x355B_131B_1FAD_3E4E;

    /// `PED::GET_SEAT_PED_IS_USING` (RVA `0x4BF4CF0` -> `0x2146820` -> `0x50E1D80`):
    /// `[ped: Entity(2)] -> i32` (`-1` driver, `0..` passengers, `-2`/`-3` unseated).
    pub const GET_SEAT_PED_IS_USING: u64 = 0xDDD5_FF1A_B189_34A8;

    /// `PED::IS_PED_SITTING_IN_VEHICLE` (RVA `0x4BF62C0` -> `0x4C06670`):
    /// `[ped: Entity(2), veh: Entity(2)] -> bool`.
    pub const IS_PED_SITTING_IN_VEHICLE: u64 = 0x86DC_F03D_57F7_55E2;

    /// `TASK::CLEAR_PED_TASKS_IMMEDIATELY` (RVA `0x44BD5C0` -> `0x1C97670` -> `0x1C976C0`):
    /// `[ped: Entity(2), p1: bool, p2: bool] -> void`.
    pub const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834C_DF67_555C_B075;

    /// `WEAPON::_GET_PED_CURRENT_HELD_WEAPON` (RVA `0x4A85C40` -> `0x213C790`):
    /// `[ped: Entity(2)] -> u32` (reads `[weapon_mgr + 0x90] -> [item + 0x28]`, `0` if empty).
    pub const GET_PED_CURRENT_HELD_WEAPON: u64 = 0xA8FE_D254_7BDA_3A0F;

    /// `WEAPON::GET_CURRENT_PED_WEAPON` (RVA `0x4A82950` -> `0x213CCD0`):
    /// `[ped: Entity(2), out_hash: *mut u32, attach_point: i32 (0), check_held: bool] -> bool`.
    pub const GET_CURRENT_PED_WEAPON: u64 = 0x465F_E2AB_C578_1BB4;

    /// `WEAPON::_GET_DEFAULT_UNARMED_WEAPON_HASH` (RVA `0x4A82C80` -> `0x213CCB0`):
    /// `[ped: Entity(2)] -> u32`.
    pub const GET_DEFAULT_UNARMED_WEAPON_HASH: u64 = 0x12D1_91DE_F700_EF66;

    /// `WEAPON::IS_WEAPON_VALID` (RVA `0x4A8BA90` -> `0x1D3ED50`):
    /// `[weapon_hash: u32] -> bool`.
    pub const IS_WEAPON_VALID: u64 = 0xA30C_CB4C_6C83_8EE9;

    /// `WEAPON::HAS_PED_GOT_WEAPON` (RVA `0x4A881D0` -> `0x1AEE780`):
    /// `[ped: Entity(2), weapon_hash: u32, flags: i32 (0), check_ammo: bool (false)] -> bool`.
    pub const HAS_PED_GOT_WEAPON: u64 = 0x770B_D743_7213_4FD0;

    /// `WEAPON::SET_CURRENT_PED_WEAPON` (RVA `0x4A8ECA0` -> `0x4AA2E50` -> `0x4AA2F10`):
    /// `[ped: Entity(2), weapon_hash: u32, equip_now: bool, attach_point: i32 (0),
    ///   p4: bool, p5: bool, p6: i32 (0)] -> void`.
    pub const SET_CURRENT_PED_WEAPON: u64 = 0xAB68_83F3_5209_6D4D;

    /// `PED::IS_PED_SHOOTING` (RVA `0x4BD1930` -> `0x2144960`):
    /// `[ped: Entity(2)] -> bool`.
    pub const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;

    /// `PED::IS_PED_RELOADING` (RVA `0x4BD1550` -> `0x2144A40`):
    /// `[ped: Entity(2)] -> bool`.
    pub const IS_PED_RELOADING: u64 = 0x739B_A6AE_DB4E_FF39;

    /// `PLAYER::IS_PLAYER_FREE_AIMING` (RVA `0x4503140` -> `0x4515A10` -> `0x4B0330`):
    /// `[player_index: i32 (0)] -> bool`.
    pub const IS_PLAYER_FREE_AIMING: u64 = 0xB41E_3162_6C90_6982;

    /// `PLAYER::IS_PLAYER_TARGETTING_ANYTHING` (RVA `0x4503370` -> `0x45158C0` -> `0x4B0330`):
    /// `[player_index: i32 (0)] -> bool`.
    pub const IS_PLAYER_TARGETTING_ANYTHING: u64 = 0xF06C_A07C_B9FA_3991;
}

/// Returns the ped currently occupying `seat` (`-1` = driver, `0..=14` = passenger)
/// in `veh`, or [`Entity::INVALID`] if empty or invalid.
pub fn get_ped_in_vehicle_seat(vm: &ScriptVm, veh: Entity, seat: i32) -> Entity {
    if !veh.is_valid() {
        return Entity::INVALID;
    }
    vm.call_raw(ids::GET_PED_IN_VEHICLE_SEAT, &[veh.lo, veh.hi, seat as u32 as u64])
        .map_or(Entity::INVALID, |r| Entity { lo: r[0], hi: r[1] })
}

/// Returns the maximum passenger seat count (excluding the driver seat) for `veh`.
pub fn get_vehicle_max_passengers(vm: &ScriptVm, veh: Entity) -> i32 {
    if !veh.is_valid() {
        return 0;
    }
    vm.call_raw(ids::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS, &[veh.lo, veh.hi])
        .map_or(0, |r| (r[0] as i32).max(0))
}

/// Returns whether `seat` in `veh` is valid and currently unoccupied.
#[allow(dead_code)]
pub fn is_vehicle_seat_free(vm: &ScriptVm, veh: Entity, seat: i32) -> bool {
    veh.is_valid()
        && vm
            .call_raw(ids::IS_VEHICLE_SEAT_FREE, &[veh.lo, veh.hi, seat as u32 as u64])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

/// Returns the seat index `ped` is currently occupying (`-1` driver, `0..` passenger,
/// or `< -1` when not seated).
pub fn get_seat_ped_is_using(vm: &ScriptVm, ped: Entity) -> i32 {
    if !ped.is_valid() {
        return i32::from(SEAT_ON_FOOT);
    }
    vm.call_raw(ids::GET_SEAT_PED_IS_USING, &[ped.lo, ped.hi])
        .map_or(i32::from(SEAT_ON_FOOT), |r| r[0] as i32)
}

/// Returns `true` if `ped` is currently seated inside `veh`.
pub fn is_ped_sitting_in_vehicle(vm: &ScriptVm, ped: Entity, veh: Entity) -> bool {
    ped.is_valid()
        && veh.is_valid()
        && vm
            .call_raw(ids::IS_PED_SITTING_IN_VEHICLE, &[ped.lo, ped.hi, veh.lo, veh.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

/// Clears active tasks on `ped` immediately (`p1 = false, p2 = true`), cleanly
/// detaching a remote ped from a vehicle seat before repositioning or despawning.
pub fn clear_ped_tasks_immediately(vm: &ScriptVm, ped: Entity) {
    if !ped.is_valid() {
        return;
    }
    let _ = vm.call_raw(ids::CLEAR_PED_TASKS_IMMEDIATELY, &[ped.lo, ped.hi, 0, 1]);
}

/// Detects the exact seat index (`-1` = driver, `0..=6` = passenger) of `ped` inside
/// `veh` by scanning `GET_PED_IN_VEHICLE_SEAT(veh, seat)` up to the vehicle's passenger
/// capacity, with `GET_SEAT_PED_IS_USING(ped)` as secondary fallback.
pub fn detect_ped_vehicle_seat(vm: &ScriptVm, ped: Entity, veh: Entity) -> i8 {
    if !ped.is_valid() || !veh.is_valid() {
        return SEAT_ON_FOOT;
    }
    let max_pax = get_vehicle_max_passengers(vm, veh).clamp(0, i32::from(MAX_PASSENGER_SEAT));
    for seat in i32::from(SEAT_DRIVER)..=max_pax {
        if get_ped_in_vehicle_seat(vm, veh, seat) == ped {
            return seat as i8;
        }
    }
    let direct = get_seat_ped_is_using(vm, ped);
    normalize_detected_seat(direct)
}

/// Normalizes a raw vehicle seat query result when the ped is known to be inside a vehicle.
#[inline]
pub fn normalize_detected_seat(raw_seat: i32) -> i8 {
    if (i32::from(SEAT_DRIVER)..=i32::from(MAX_PASSENGER_SEAT)).contains(&raw_seat) {
        raw_seat as i8
    } else {
        SEAT_DRIVER
    }
}

pub fn get_default_unarmed_weapon_hash(vm: &ScriptVm, ped: Entity) -> u32 {
    if !ped.is_valid() {
        return 0;
    }
    vm.call_raw(ids::GET_DEFAULT_UNARMED_WEAPON_HASH, &[ped.lo, ped.hi])
        .map_or(0, |r| r[0] as u32)
}

pub fn get_ped_current_held_weapon(vm: &ScriptVm, ped: Entity) -> u32 {
    if !ped.is_valid() {
        return 0;
    }
    vm.call_raw(ids::GET_PED_CURRENT_HELD_WEAPON, &[ped.lo, ped.hi])
        .map_or(0, |r| r[0] as u32)
}

pub fn get_current_ped_weapon(vm: &ScriptVm, ped: Entity) -> Option<u32> {
    if !ped.is_valid() {
        return None;
    }
    let mut hash = 0u32;
    let ok = vm
        .call_raw(
            ids::GET_CURRENT_PED_WEAPON,
            &[ped.lo, ped.hi, (&raw mut hash) as u64, 0, 0],
        )
        .is_some_and(|r| (r[0] & 0xFF) != 0);
    (ok && hash != 0).then_some(hash)
}

/// Reads the local player ped's active weapon hash, normalizing unarmed/holstered to `0`.
pub fn get_local_weapon_hash(vm: &ScriptVm, ped: Entity) -> u32 {
    if !ped.is_valid() {
        return 0;
    }
    let unarmed = get_default_unarmed_weapon_hash(vm, ped);
    let held = get_ped_current_held_weapon(vm, ped);
    if held != 0 && held != unarmed {
        return held;
    }
    if let Some(selected) = get_current_ped_weapon(vm, ped)
        && selected != 0
        && selected != unarmed
    {
        return selected;
    }
    0
}

pub fn is_weapon_valid(vm: &ScriptVm, weapon_hash: u32) -> bool {
    weapon_hash != 0
        && vm
            .call_raw(ids::IS_WEAPON_VALID, &[u64::from(weapon_hash)])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

pub fn has_ped_got_weapon(vm: &ScriptVm, ped: Entity, weapon_hash: u32) -> bool {
    ped.is_valid()
        && weapon_hash != 0
        && vm
            .call_raw(
                ids::HAS_PED_GOT_WEAPON,
                &[ped.lo, ped.hi, u64::from(weapon_hash), 0, 0],
            )
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

pub fn is_ped_shooting(vm: &ScriptVm, ped: Entity) -> bool {
    ped.is_valid()
        && vm
            .call_raw(ids::IS_PED_SHOOTING, &[ped.lo, ped.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

pub fn is_ped_reloading(vm: &ScriptVm, ped: Entity) -> bool {
    ped.is_valid()
        && vm
            .call_raw(ids::IS_PED_RELOADING, &[ped.lo, ped.hi])
            .is_some_and(|r| (r[0] & 0xFF) != 0)
}

pub fn is_player_free_aiming(vm: &ScriptVm, player_index: i32) -> bool {
    vm.call_raw(ids::IS_PLAYER_FREE_AIMING, &[player_index as u32 as u64])
        .is_some_and(|r| (r[0] & 0xFF) != 0)
}

pub fn is_player_targetting_anything(vm: &ScriptVm, player_index: i32) -> bool {
    vm.call_raw(ids::IS_PLAYER_TARGETTING_ANYTHING, &[player_index as u32 as u64])
        .is_some_and(|r| (r[0] & 0xFF) != 0)
}

/// Reads the local player's combined aiming, shooting, and reloading flags.
pub fn read_local_aim_flags(vm: &ScriptVm, ped: Entity) -> u8 {
    let mut flags = 0u8;
    if is_player_free_aiming(vm, 0) || is_player_targetting_anything(vm, 0) {
        flags |= AIM_FLAG_AIMING;
    }
    if is_ped_shooting(vm, ped) {
        flags |= AIM_FLAG_SHOOTING;
    }
    if is_ped_reloading(vm, ped) {
        flags |= AIM_FLAG_RELOADING;
    }
    flags
}

/// Safely equips `weapon_hash` on a spawned remote ped ONLY if the weapon hash is
/// valid and already present in that ped's inventory (or unarmed when `0`).
pub fn try_equip_remote_weapon(vm: &ScriptVm, ped: Entity, weapon_hash: u32) -> bool {
    if !ped.is_valid() {
        return false;
    }
    let target = if weapon_hash == 0 {
        let unarmed = get_default_unarmed_weapon_hash(vm, ped);
        if unarmed == 0 {
            return false;
        }
        unarmed
    } else {
        if !is_weapon_valid(vm, weapon_hash) || !has_ped_got_weapon(vm, ped, weapon_hash) {
            return false;
        }
        weapon_hash
    };
    vm.call_raw(
        ids::SET_CURRENT_PED_WEAPON,
        &[ped.lo, ped.hi, u64::from(target), 1, 0, 0, 0, 0],
    )
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn stage2_native_ids_are_nonzero_and_unique() {
        let all = [
            ids::GET_PED_IN_VEHICLE_SEAT,
            ids::GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS,
            ids::IS_VEHICLE_SEAT_FREE,
            ids::GET_SEAT_PED_IS_USING,
            ids::IS_PED_SITTING_IN_VEHICLE,
            ids::CLEAR_PED_TASKS_IMMEDIATELY,
            ids::GET_PED_CURRENT_HELD_WEAPON,
            ids::GET_CURRENT_PED_WEAPON,
            ids::GET_DEFAULT_UNARMED_WEAPON_HASH,
            ids::IS_WEAPON_VALID,
            ids::HAS_PED_GOT_WEAPON,
            ids::SET_CURRENT_PED_WEAPON,
            ids::IS_PED_SHOOTING,
            ids::IS_PED_RELOADING,
            ids::IS_PLAYER_FREE_AIMING,
            ids::IS_PLAYER_TARGETTING_ANYTHING,
        ];
        let mut uniq = HashSet::new();
        for id in all {
            assert_ne!(id, 0);
            assert!(uniq.insert(id), "duplicate Stage-2 native id {id:#018x}");
        }
    }

    #[test]
    fn normalize_detected_seat_clamps_invalid_values_to_driver() {
        assert_eq!(normalize_detected_seat(-1), SEAT_DRIVER);
        assert_eq!(normalize_detected_seat(0), 0);
        assert_eq!(normalize_detected_seat(6), 6);
        assert_eq!(normalize_detected_seat(-3), SEAT_DRIVER);
        assert_eq!(normalize_detected_seat(99), SEAT_DRIVER);
    }
}
