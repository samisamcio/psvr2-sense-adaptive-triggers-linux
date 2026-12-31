//! STRIDE VR (`StrideClient-Win64-Shipping.exe`, UE 4.27.2) read-only weapon & ammo evaluator.

use psvr2_core::TriggerEffect;

use crate::ue4::{STRIDE_GLOBALS, Ue4Globals, Ue4Reader};

pub const STRIDE_EXE: &str = "StrideClient-Win64-Shipping.exe";
pub const STRIDE_UE4_GLOBALS: Ue4Globals = STRIDE_GLOBALS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrideHandEval {
    pub effect: TriggerEffect,
    pub label: String,
    pub udp_json: String,
}

fn read_bool_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<bool> {
    let p = ue.find_property(obj, name).ok()??;
    let v = ue.mem.read_u8(obj + p.offset).ok()?;
    Some(v != 0)
}

fn read_u8_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<u8> {
    let p = ue.find_property(obj, name).ok()??;
    ue.mem.read_u8(obj + p.offset).ok()
}

fn read_i32_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<i32> {
    let p = ue.find_property(obj, name).ok()??;
    ue.mem.read_i32(obj + p.offset).ok()
}

pub fn evaluate_stride_hand(
    ue: &mut Ue4Reader,
    hand_str: &str,
    controller: u64,
) -> StrideHandEval {
    let off_json = format!("{{\"hand\":\"{hand_str}\",\"mode\":\"off\"}}");
    if controller < 0x10000 {
        return StrideHandEval {
            effect: TriggerEffect::Off,
            label: "No controller -> Off".to_string(),
            udp_json: off_json,
        };
    }

    let Some(gun) = ue.read_object_prop(controller, "PistolInHand").ok().flatten() else {
        return StrideHandEval {
            effect: TriggerEffect::Off,
            label: "No weapon object -> Off".to_string(),
            udp_json: off_json,
        };
    };

    let equipped = read_bool_prop(ue, gun, "isEquiped").unwrap_or(false);
    if !equipped {
        return StrideHandEval {
            effect: TriggerEffect::Off,
            label: "Holstered / Empty hand -> Off".to_string(),
            udp_json: off_json,
        };
    }

    let ammo = read_i32_prop(ue, gun, "CurrentAmmo").unwrap_or(1);
    let max_ammo = read_i32_prop(ue, gun, "MaxAmmo").unwrap_or(1);
    let infinite = read_bool_prop(ue, gun, "InfiniteAmmo").unwrap_or(false);
    // Verified live in STRIDE VR RAM:
    //   WeaponType == 0 -> Pistol (7/7, SK_Colt1911)
    //   WeaponType == 1 -> UZI / SMG (25/25)
    //   WeaponType == 2 -> Shotgun (2/2)
    let weapon_type = read_u8_prop(ue, gun, "WeaponType").unwrap_or(0);

    if !infinite && ammo <= 0 {
        return StrideHandEval {
            effect: TriggerEffect::Off,
            label: format!("EMPTY ({ammo}/{max_ammo}) -> Off"),
            udp_json: off_json,
        };
    }

    match weapon_type {
        1 => StrideHandEval {
            effect: TriggerEffect::Vibration {
                position: 2,
                amplitude: 7,
                frequency: 35,
            },
            label: format!("UZI / SMG ({ammo}/{max_ammo}) -> Vibration 35 Hz"),
            udp_json: format!(
                "{{\"hand\":\"{hand_str}\",\"mode\":\"vibration\",\"position\":2,\"amplitude\":7,\"frequency\":35}}"
            ),
        },
        2 => StrideHandEval {
            effect: TriggerEffect::Weapon {
                start_position: 2,
                end_position: 8,
                strength: 8,
            },
            label: format!("SHOTGUN ({ammo}/{max_ammo}) -> Heavy Break (8)"),
            udp_json: format!(
                "{{\"hand\":\"{hand_str}\",\"mode\":\"weapon\",\"start_position\":2,\"end_position\":8,\"strength\":8}}"
            ),
        },
        _ => StrideHandEval {
            effect: TriggerEffect::Weapon {
                start_position: 2,
                end_position: 4,
                strength: 3,
            },
            label: format!("PISTOL ({ammo}/{max_ammo}) -> Crisp Click (3)"),
            udp_json: format!(
                "{{\"hand\":\"{hand_str}\",\"mode\":\"weapon\",\"start_position\":2,\"end_position\":4,\"strength\":3}}"
            ),
        },
    }
}

pub fn evaluate_stride_pawn(ue: &mut Ue4Reader, pawn: u64) -> (StrideHandEval, StrideHandEval) {
    let left_ctrl = ue
        .read_object_prop(pawn, "LeftController")
        .ok()
        .flatten()
        .unwrap_or(0);
    let right_ctrl = ue
        .read_object_prop(pawn, "RightController")
        .ok()
        .flatten()
        .unwrap_or(0);

    (
        evaluate_stride_hand(ue, "left", left_ctrl),
        evaluate_stride_hand(ue, "right", right_ctrl),
    )
}
