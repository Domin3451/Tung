//! Where the player sits, for the mouse and keyboard controls (`mouse::set_seat_check`): on
//! foot, at a car's or bike's wheel, on a bicycle, at an aircraft's controls, or in the
//! title's menus (pause, frontend, loading). The seat picks which keys do what
//! (`gameinput::mouse`'s scopes) and which key caps the prompts show.
//!
//! Read from the title's memory the way Darner reads it (`mousehook`, GPL-3.0-or-later). Every
//! address is build `b99f876b` (PE time stamp `6AF783D4`): a function's prologue is checked
//! first, and on another build the player is taken to be on foot.

use std::sync::atomic::{AtomicUsize, Ordering};

use larp_hle::modules::gameinput::mouse;

/// A function of the checked build (the camera's look), its first bytes: the build check.
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

/// Frontend and pause globals (bytes) and the local player's info (pointer).
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;

static BASE: AtomicUsize = AtomicUsize::new(0);

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// # Safety
/// `base` is the mapped title image.
unsafe fn read<T: Copy>(base: usize, rva: usize) -> T {
    unsafe { ((base + rva) as *const T).read_unaligned() }
}

/// In the pause menu, a frontend screen, or before the player exists.
fn paused(base: usize) -> bool {
    // SAFETY: data globals of the checked build's mapped image.
    unsafe {
        read::<u8>(base, UI_FRONTEND_ACTIVE) != 0
            || read::<u8>(base, USER_PAUSE) != 0
            || read::<u8>(base, MENU_PAUSE) != 0
            || read::<u8>(base, SYS_PAUSE) != 0
            || read::<u64>(base, LOCAL_PLAYER) == 0
    }
}

// Where the local player sits, read from the title's memory as Darner's
// `mousehook::vehicle_seat` reads it (GPL-3.0-or-later).

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// # Safety
/// `map` and `pools` are the title's component tables.
unsafe fn ecs_slot_ptr(ent_idx: usize, stride: usize, map: u64, pools: u64, comp_id: usize) -> Option<u64> {
    if ent_idx == INVALID_HANDLE_IDX as usize || !(1..=512).contains(&stride) || comp_id >= stride || !ptr_ok_u16(map) || !ptr_ok(pools) {
        return None;
    }
    unsafe {
        let slot = (map as *const u16).add(ent_idx * stride + comp_id).read_unaligned();
        if slot == 0xffff {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some(comp)
    }
}

/// # Safety
/// `base` is the checked build's mapped image.
unsafe fn ped_ecs_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    let ent_idx = (ped_handle & INVALID_HANDLE_IDX) as usize;
    unsafe {
        let stride = read::<u32>(base, PED_COMP_STRIDE) as usize;
        let map = read::<u64>(base, PED_COMP_MAP);
        let pools = read::<u64>(base, PED_COMP_POOLS);
        ecs_slot_ptr(ent_idx, stride, map, pools, comp_id)
    }
}

/// # Safety
/// As [`ped_ecs_comp`].
unsafe fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    unsafe {
        let mut pool = read::<u64>(base, PED_POOL);
        if !ptr_ok(pool) {
            pool = read::<u64>(base, ENTITY_POOL_PED);
        }
        if !ptr_ok(pool) {
            return None;
        }
        let storage = (pool as *const u64).read_unaligned();
        let elem_size = u64::from(((pool + 0x08) as *const u32).read_unaligned());
        let flags_ptr = ((pool + 0x28) as *const u64).read_unaligned();
        let occ_mask = ((pool + 0x30) as *const u32).read_unaligned();
        if !ptr_ok(storage) || !ptr_ok(flags_ptr) || occ_mask == 0 || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let flag = ((flags_ptr + u64::from(idx) * 4) as *const u32).read_unaligned();
        if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
            return None;
        }
        let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
        (ptr_ok(ped) && ((ped + 0x30) as *const u8).read() == ENTITY_TYPE_PED).then_some(ped)
    }
}

/// # Safety
/// As [`ped_ecs_comp`]; `player` checked.
unsafe fn vehicle_ped_is_in(base: usize, player: u64, ped_handle: u32) -> Option<u64> {
    unsafe {
        if ((player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        if let Some(comp) = ped_ecs_comp(base, ped_handle, PED_COMP_VEHICLE) {
            let flags = ((comp + 0x10) as *const u32).read_unaligned();
            let veh = ((comp + 0x898) as *const u64).read_unaligned();
            if (flags & PED_IN_VEHICLE_BIT) != 0 && ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        if let Some(comp) = ped_ecs_comp(base, ped_handle, PED_COMP_VEH_ALT)
            && (((comp + 0xdb2) as *const u8).read() & 1) != 0
        {
            let veh = ((comp + 0xda0) as *const u64).read_unaligned();
            if ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        None
    }
}

/// # Safety
/// As [`ped_ecs_comp`]; `veh` a checked vehicle.
unsafe fn is_driver(base: usize, veh: u64, player: u64) -> bool {
    unsafe {
        let veh_handle = ((veh + 0x9c) as *const u32).read_unaligned();
        if (veh_handle & 0x003e_0000) != 0x0004_0000 {
            return false;
        }
        let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
        let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
        let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
        let stride = ((reg + 0x14) as *const u32).read_unaligned() as usize;
        let comp_slot = *((reg + VEH_SEAT_COMP_SLOT_OFF) as *const u8) as usize;
        if comp_slot == 0xff {
            return false;
        }
        let map = ((reg + 0x20) as *const u64).read_unaligned();
        let pools = ((reg + 0x30) as *const u64).read_unaligned();
        let Some(seat_comp) = ecs_slot_ptr(ent_idx, stride, map, pools, comp_slot) else {
            return false;
        };
        let seat_mgr = seat_comp + 0x40;
        let driver_seat = *(seat_mgr as *const u8) as usize;
        if driver_seat > 0x0f {
            return false;
        }
        let ped_ref = ((seat_mgr + 0x44 + (driver_seat * 4) as u64) as *const u32).read_unaligned();
        ped_from_pool_ref(base, ped_ref) == Some(player)
    }
}

/// # Safety
/// `veh` a checked vehicle.
/// The vehicle is a bicycle (`eVehicleType` 8, as Darner's `VEH_MODEL_TYPE_OFF` notes).
unsafe fn is_bicycle(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info) || (((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK) != MODEL_TYPE_VEHICLE {
            return false;
        }
        ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned() == 8
    }
}

unsafe fn is_aircraft(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info) || (((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK) != MODEL_TYPE_VEHICLE {
            return false;
        }
        let veh_type = ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned();
        veh_type <= 6 && ((VEH_TYPE_AIRCRAFT_MASK >> veh_type) & 1) != 0
    }
}

/// Where the local player sits, outside menus and pauses (in them: on foot): at a vehicle's
/// wheel, at an aircraft's controls, or neither.
fn seat() -> mouse::Seat {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return mouse::Seat::OnFoot;
    }
    if paused(base) {
        return mouse::Seat::Menu;
    }
    // SAFETY: the checked build's globals; every pointer is checked before it is read.
    unsafe {
        let player = read::<u64>(base, LOCAL_PLAYER);
        if !ptr_ok(player) {
            return mouse::Seat::OnFoot;
        }
        let ped_handle = ((player + 0x9c) as *const u32).read_unaligned();
        match vehicle_ped_is_in(base, player, ped_handle) {
            Some(veh) if is_driver(base, veh, player) => {
                if is_aircraft(veh) {
                    mouse::Seat::Pilot
                } else if is_bicycle(veh) {
                    mouse::Seat::Cyclist
                } else {
                    mouse::Seat::Driver
                }
            }
            _ => mouse::Seat::OnFoot,
        }
    }
}

/// Gives the controls the seat check, on the checked build only.
pub fn install(base: usize) {
    // SAFETY: the mapped title image, read before it runs.
    let prologue = unsafe { std::slice::from_raw_parts((base + LOOK_PULL) as *const u8, LOOK_PULL_PROLOGUE.len()) };
    if prologue != LOOK_PULL_PROLOGUE {
        tracing::warn!(found = ?prologue, "seat check skipped: another build; the keys work as on foot everywhere");
        return;
    }
    BASE.store(base, Ordering::Release);
    mouse::set_seat_check(seat);
    tracing::info!("seat check placed: the keys follow the player's seat");
}
