//! Hardware-verified Sony PSVR2 Sense Bluetooth HID Output Report `0x31` builder.
//!
//! Verified directly against live PlayStation VR2 Sense controllers
//! (`054C:0E45` Left and `054C:0E46` Right) over Bluetooth HID (`hidraw`):
//! - Byte  0:      `0x31` (Bluetooth Output Report ID, 78 bytes total)
//! - Byte  1:      `(seq & 0x0F) << 4` (4-bit rolling sequence counter)
//! - Byte  2:      `0x10` (Sony BT output tag)
//! - Byte  3:      `0x04` (`valid_flag0`: adaptive trigger motor enable for BOTH Left & Right Sense)
//! - Byte  4:      `0x00` (`valid_flag1`: untouched so Monado's IR tracking LEDs stay intact)
//! - Bytes 5..7:   `0x00, 0x00` (rumble / reserved: untouched)
//! - Bytes 7..18:  11-byte adaptive trigger effect block (`[opcode, p0..p9]`)
//! - Bytes 18..74: `0x00` padding
//! - Bytes 74..78: Little-endian IEEE 802.3 CRC-32 seeded with `0xA2` over bytes `0..74`

use crate::crc32::crc32_bt_output;
use crate::effects::TriggerEffect;

pub const SONY_VID: u16 = 0x054C;
pub const PSVR2_SENSE_LEFT_PID: u16 = 0x0E45;
pub const PSVR2_SENSE_RIGHT_PID: u16 = 0x0E46;

pub const BT_REPORT_ID_OUTPUT: u8 = 0x31;
pub const BT_FEATURE_REPORT_CALIBRATION: u8 = 0x05;
/// Real PSVR2 Sense Feature Report `0x05` size from HID descriptor (`0x3F + 1 = 64`).
pub const BT_FEATURE_REPORT_05_LEN: usize = 64;
/// Real PSVR2 Sense Bluetooth Input & Output Report `0x31` size (`0x4D + 1 = 78`).
pub const BT_OUTPUT_REPORT_LEN: usize = 78;
pub const DS_OUTPUT_TAG: u8 = 0x10;

/// Adaptive trigger enable bit in `valid_flag0` for BOTH Left (`0E45`) and Right (`0E46`) Sense.
pub const SENSE_VALID_FLAG0_TRIGGER_ENABLE: u8 = 0x04;
/// Rumble / LRA haptic motor enable bits in `valid_flag0` (`COMPATIBLE_VIBRATION | HAPTICS_SELECT`).
/// Leaves trigger motor (`0x04`) and `valid_flag1` (Monado IR LEDs) completely untouched.
pub const SENSE_VALID_FLAG0_RUMBLE_ENABLE: u8 = 0x03;

pub const OFFSET_VALID_FLAG0: usize = 3;
pub const OFFSET_MOTOR_RIGHT: usize = 5;
pub const OFFSET_MOTOR_LEFT: usize = 6;
pub const OFFSET_SENSE_TRIGGER: usize = 7;
pub const OFFSET_CRC32: usize = 74;

/// Decoded live hardware feedback from PSVR2 Sense Input Report `0x31` (78 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SenseInputFeedback {
    pub trigger_analog: u8,
    pub battery_level: u8,
    pub trigger_status_byte41: u8,
    /// Hardware-reported active trigger mode (`input[42]`):
    /// 0=Off, 1=Feedback, 2=Weapon, 3=Vibration, 4=Bow, 5=Galloping, 6=Machine.
    pub active_mode_code: u8,
}

impl SenseInputFeedback {
    pub fn parse(report: &[u8]) -> Option<Self> {
        if report.len() < 44 || report[0] != BT_REPORT_ID_OUTPUT {
            return None;
        }
        Some(Self {
            trigger_analog: report[4],
            battery_level: report[33] & 0x0F,
            trigger_status_byte41: report[41],
            active_mode_code: report[42],
        })
    }

    pub fn active_mode_name(&self) -> &'static str {
        match self.active_mode_code {
            0x00 => "Off",
            0x01 => "Feedback (0x21)",
            0x02 => "Weapon (0x25)",
            0x03 => "Vibration (0x26)",
            0x04 => "Bow (0x22)",
            0x05 => "Galloping (0x23)",
            0x06 => "Machine (0x27)",
            _ => "Unknown",
        }
    }
}

/// Builds a signed 78-byte Bluetooth HID output report (`0x31`) for a PSVR2 Sense controller
/// (Left or Right), updating ONLY the adaptive trigger motor without touching rumble or IR LEDs.
pub fn build_sense_bt_trigger_report(
    effect: &TriggerEffect,
    seq: u8,
) -> [u8; BT_OUTPUT_REPORT_LEN] {
    let mut buf = [0u8; BT_OUTPUT_REPORT_LEN];
    let block = effect.encode();

    buf[0] = BT_REPORT_ID_OUTPUT;
    buf[1] = (seq & 0x0F) << 4;
    buf[2] = DS_OUTPUT_TAG;
    buf[OFFSET_VALID_FLAG0] = SENSE_VALID_FLAG0_TRIGGER_ENABLE;
    // buf[4] (valid_flag1) stays 0x00 so Monado's IR tracking LEDs and haptics stay untouched.
    buf[OFFSET_SENSE_TRIGGER..OFFSET_SENSE_TRIGGER + 11].copy_from_slice(&block);

    let crc = crc32_bt_output(&buf[..OFFSET_CRC32]);
    buf[OFFSET_CRC32..OFFSET_CRC32 + 4].copy_from_slice(&crc.to_le_bytes());

    buf
}

/// Builds a signed 78-byte Bluetooth HID output report (`0x31`) for a PSVR2 Sense controller
/// (Left or Right), updating ONLY the haptic/rumble motor (`valid_flag0 = 0x03`) without
/// touching the active adaptive trigger effect or Monado's IR tracking LEDs (`valid_flag1 = 0x00`).
pub fn build_sense_bt_haptic_report(
    intensity: u8,
    seq: u8,
) -> [u8; BT_OUTPUT_REPORT_LEN] {
    let mut buf = [0u8; BT_OUTPUT_REPORT_LEN];

    buf[0] = BT_REPORT_ID_OUTPUT;
    buf[1] = (seq & 0x0F) << 4;
    buf[2] = DS_OUTPUT_TAG;
    buf[OFFSET_VALID_FLAG0] = SENSE_VALID_FLAG0_RUMBLE_ENABLE;
    // buf[4] (valid_flag1) stays 0x00 so Monado's IR tracking LEDs stay untouched.
    buf[OFFSET_MOTOR_RIGHT] = intensity;
    buf[OFFSET_MOTOR_LEFT] = intensity;

    let crc = crc32_bt_output(&buf[..OFFSET_CRC32]);
    buf[OFFSET_CRC32..OFFSET_CRC32 + 4].copy_from_slice(&crc.to_le_bytes());

    buf
}

/// Formats a byte slice as space-separated uppercase hex.
pub fn format_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sense_report_offset_7_flag_04_and_crc() {
        let eff = TriggerEffect::Weapon {
            start_position: 2,
            end_position: 6,
            strength: 8,
        };
        let pkt = build_sense_bt_trigger_report(&eff, 3);
        assert_eq!(pkt.len(), 78);
        assert_eq!(pkt[0], 0x31);
        assert_eq!(pkt[1], 0x30);
        assert_eq!(pkt[2], 0x10);
        assert_eq!(pkt[3], 0x04);
        assert_eq!(pkt[4], 0x00); // Monado-safe
        assert_eq!(pkt[7], 0x25);
        assert_eq!(pkt[8], 0x44);
        assert_eq!(pkt[9], 0x00);
        assert_eq!(pkt[10], 0x07);

        let expected_crc = crc32_bt_output(&pkt[..74]);
        let stored_crc = u32::from_le_bytes([pkt[74], pkt[75], pkt[76], pkt[77]]);
        assert_eq!(stored_crc, expected_crc);
    }

    #[test]
    fn sense_haptic_report_flags_03_and_crc() {
        let pkt = build_sense_bt_haptic_report(220, 5);
        assert_eq!(pkt.len(), 78);
        assert_eq!(pkt[0], 0x31);
        assert_eq!(pkt[1], 0x50);
        assert_eq!(pkt[2], 0x10);
        assert_eq!(pkt[3], 0x03);
        assert_eq!(pkt[4], 0x00); // Monado-safe
        assert_eq!(pkt[5], 220);
        assert_eq!(pkt[6], 220);
        let expected_crc = crc32_bt_output(&pkt[..74]);
        let stored_crc = u32::from_le_bytes([pkt[74], pkt[75], pkt[76], pkt[77]]);
        assert_eq!(stored_crc, expected_crc);
    }
}
