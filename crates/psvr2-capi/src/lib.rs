//! C ABI (`libpsvr2_triggers.so`) for direct integration from C, C++, C# (P/Invoke),
//! Godot, Unity, or a Monado/OpenXR plugin.

use std::ffi::{c_int, c_void};
use psvr2_core::{ControllerManager, Hand, ManagerConfig, TriggerEffect};

pub struct Psvr2Context {
    mgr: ControllerManager,
}

fn hand_from_i32(hand: c_int) -> Hand {
    match hand {
        1 => Hand::Left,
        2 => Hand::Right,
        _ => Hand::Both,
    }
}

/// Creates a new PSVR2 Sense controller manager and scans `/dev/hidraw*`.
/// Caller must free with `psvr2_destroy`.
#[unsafe(no_mangle)]
pub extern "C" fn psvr2_create() -> *mut c_void {
    let ctx = Box::new(Psvr2Context {
        mgr: ControllerManager::new(ManagerConfig::default()),
    });
    Box::into_raw(ctx) as *mut c_void
}

/// Destroys the context, resets triggers to Off, and releases `/dev/hidraw*` handles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_destroy(ctx: *mut c_void) {
    if !ctx.is_null() {
        let mut boxed = unsafe { Box::from_raw(ctx as *mut Psvr2Context) };
        let _ = boxed.mgr.reset_all("capi");
    }
}

/// Rescans `/sys/class/hidraw` for Bluetooth PSVR2 Sense controllers.
/// Returns number of connected controllers (0..=2).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_rescan(ctx: *mut c_void) -> c_int {
    let Some(c) = (unsafe { (ctx as *mut Psvr2Context).as_mut() }) else {
        return -1;
    };
    c.mgr.rescan();
    c.mgr.connected_count() as c_int
}

/// Sends 64-byte HID Feature Report `0x05` to unlock extended BT mode on `hand`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_init_feature05(ctx: *mut c_void, hand: c_int) -> c_int {
    let Some(c) = (unsafe { (ctx as *mut Psvr2Context).as_mut() }) else {
        return -1;
    };
    match c.mgr.init_feature05(hand_from_i32(hand)) {
        Ok(_) => 0,
        Err(_) => -2,
    }
}

/// Disables the adaptive trigger (`0x05`) for `hand` (0=Both, 1=Left, 2=Right).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_off(ctx: *mut c_void, hand: c_int) -> c_int {
    apply(ctx, hand, TriggerEffect::Off)
}

/// Sets constant resistance Feedback (`0x21`). `position`: 0..=9, `strength`: 0..=8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_feedback(
    ctx: *mut c_void,
    hand: c_int,
    position: u8,
    strength: u8,
) -> c_int {
    apply(ctx, hand, TriggerEffect::Feedback { position, strength })
}

/// Sets Weapon click/break effect (`0x25`). `start`: 2..=7, `end`: 3..=8, `strength`: 1..=8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_weapon(
    ctx: *mut c_void,
    hand: c_int,
    start_position: u8,
    end_position: u8,
    strength: u8,
) -> c_int {
    apply(
        ctx,
        hand,
        TriggerEffect::Weapon {
            start_position,
            end_position,
            strength,
        },
    )
}

/// Sets Vibration / Full-Auto effect (`0x26`). `position`: 0..=9, `amplitude`: 1..=8, `frequency`: 1..=255.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_vibration(
    ctx: *mut c_void,
    hand: c_int,
    position: u8,
    amplitude: u8,
    frequency: u8,
) -> c_int {
    apply(
        ctx,
        hand,
        TriggerEffect::Vibration {
            position,
            amplitude,
            frequency,
        },
    )
}

/// Sets Bow effect (`0x22`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_bow(
    ctx: *mut c_void,
    hand: c_int,
    start_position: u8,
    end_position: u8,
    strength: u8,
    snap_force: u8,
) -> c_int {
    apply(
        ctx,
        hand,
        TriggerEffect::Bow {
            start_position,
            end_position,
            strength,
            snap_force,
        },
    )
}

/// Sends a raw 11-byte Sony trigger effect block (`[mode, p0..p9]`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn psvr2_trigger_raw(
    ctx: *mut c_void,
    hand: c_int,
    block_11: *const u8,
) -> c_int {
    if block_11.is_null() {
        return -1;
    }
    let slice = unsafe { std::slice::from_raw_parts(block_11, 11) };
    let mut bytes = [0u8; 11];
    bytes.copy_from_slice(slice);
    apply(ctx, hand, TriggerEffect::Raw { bytes })
}

fn apply(ctx: *mut c_void, hand: c_int, effect: TriggerEffect) -> c_int {
    let Some(c) = (unsafe { (ctx as *mut Psvr2Context).as_mut() }) else {
        return -1;
    };
    match c.mgr.apply_effect(hand_from_i32(hand), effect, "capi") {
        Ok(()) => 0,
        Err(_) => -2,
    }
}
