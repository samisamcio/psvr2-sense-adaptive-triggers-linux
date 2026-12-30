//! Adaptive trigger effect definitions and 11-byte Sony DualSense / PSVR2 Sense encoder.
//!
//! Encodings follow Sony's official 10-zone trigger actuator protocol (modes `0x05`, `0x21`,
//! `0x25`, `0x26`) plus the community-documented extended firmware modes (`0x22` Bow,
//! `0x23` Galloping, `0x27` Machine) used by DSX and PSVR2Toolkit.

use crate::json::{escape_json_str, JsonValue};

/// Target PSVR2 Sense controller hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hand {
    Left,
    Right,
    Both,
}

impl Hand {
    pub fn as_str(&self) -> &'static str {
        match self {
            Hand::Left => "left",
            Hand::Right => "right",
            Hand::Both => "both",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "left" | "l" | "l2" | "1" => Some(Hand::Left),
            "right" | "r" | "r2" | "2" => Some(Hand::Right),
            "both" | "all" | "0" => Some(Hand::Both),
            _ => None,
        }
    }
}

/// Hardware opcode byte (index 0 of the 11-byte trigger effect block).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectOpcode {
    Off = 0x05,
    Feedback = 0x21,
    Bow = 0x22,
    Galloping = 0x23,
    Weapon = 0x25,
    Vibration = 0x26,
    Machine = 0x27,
}

/// High-level adaptive trigger effect specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerEffect {
    /// Disable adaptive trigger motor and return to neutral (`0x05`).
    Off,

    /// Constant resistance from `position` (0..=9) through end of travel (`0x21`).
    /// `strength`: 0..=8 (0 acts as Off).
    Feedback { position: u8, strength: u8 },

    /// Linearly interpolated resistance from `start_position` (0..=8) to `end_position` (1..=9)
    /// with force ramping from `start_strength` (1..=8) to `end_strength` (1..=8) (`0x21`).
    SlopeFeedback {
        start_position: u8,
        end_position: u8,
        start_strength: u8,
        end_strength: u8,
    },

    /// Custom per-zone resistance across all 10 trigger zones (`0x21`).
    /// Each entry is 0..=8 (0 = zone inactive).
    MultiplePositionFeedback { strengths: [u8; 10] },

    /// Semi-automatic weapon trigger click/break (`0x25`).
    /// Resistance holds between `start_position` (2..=7) and `end_position` (start+1..=8),
    /// then snaps loose. `strength`: 1..=8.
    Weapon {
        start_position: u8,
        end_position: u8,
        strength: u8,
    },

    /// Continuous vibration past `position` (0..=9) (`0x26`).
    /// `amplitude`: 1..=8, `frequency`: 1..=255 Hz.
    Vibration {
        position: u8,
        amplitude: u8,
        frequency: u8,
    },

    /// Custom per-zone vibration amplitudes (0..=8) across 10 zones at `frequency` (1..=255 Hz) (`0x26`).
    MultiplePositionVibration {
        frequency: u8,
        amplitudes: [u8; 10],
    },

    /// Bowstring pull & snap-back (`0x22`, extended firmware mode).
    /// `start_position`: 0..=7, `end_position`: start+1..=8, `strength`: 1..=8, `snap_force`: 1..=8.
    Bow {
        start_position: u8,
        end_position: u8,
        strength: u8,
        snap_force: u8,
    },

    /// Rhythmic dual-pulse galloping resistance (`0x23`, extended firmware mode).
    /// `start_position`: 0..=8, `end_position`: start+1..=9,
    /// `first_foot`: 0..=6, `second_foot`: first+1..=7, `frequency`: 1..=255 Hz.
    Galloping {
        start_position: u8,
        end_position: u8,
        first_foot: u8,
        second_foot: u8,
        frequency: u8,
    },

    /// Heavy machinery oscillating dual-amplitude rumble (`0x27`, extended firmware mode).
    /// `start_position`: 1..=8, `end_position`: start+1..=9,
    /// `amplitude_a`: 0..=7, `amplitude_b`: 0..=7, `frequency`: 1..=255, `period`: 0..=255 (tenths of a second).
    Machine {
        start_position: u8,
        end_position: u8,
        amplitude_a: u8,
        amplitude_b: u8,
        frequency: u8,
        period: u8,
    },

    /// Raw 11-byte trigger effect payload (`[mode, p0..p9]`) for low-level experiments.
    Raw { bytes: [u8; 11] },
}

impl Default for TriggerEffect {
    fn default() -> Self {
        TriggerEffect::Off
    }
}

impl TriggerEffect {
    /// Mode name used by the clean REST/WebSocket API.
    pub fn mode_name(&self) -> &'static str {
        match self {
            TriggerEffect::Off => "off",
            TriggerEffect::Feedback { .. } => "feedback",
            TriggerEffect::SlopeFeedback { .. } => "slope_feedback",
            TriggerEffect::MultiplePositionFeedback { .. } => "multi_feedback",
            TriggerEffect::Weapon { .. } => "weapon",
            TriggerEffect::Vibration { .. } => "vibration",
            TriggerEffect::MultiplePositionVibration { .. } => "multi_vibration",
            TriggerEffect::Bow { .. } => "bow",
            TriggerEffect::Galloping { .. } => "galloping",
            TriggerEffect::Machine { .. } => "machine",
            TriggerEffect::Raw { .. } => "raw",
        }
    }

    /// Encodes the effect into the exact 11-byte Sony HID trigger motor block `[mode, p0..p9]`.
    pub fn encode(&self) -> [u8; 11] {
        let mut out = [0u8; 11];
        match *self {
            TriggerEffect::Off => {
                out[0] = EffectOpcode::Off as u8;
            }
            TriggerEffect::Feedback { position, strength } => {
                let pos = position.min(9);
                let str_val = strength.min(8);
                if str_val == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let force_bits = ((str_val - 1) & 0x07) as u32;
                let mut active_zones: u16 = 0;
                let mut force_zones: u32 = 0;
                for i in pos..10 {
                    active_zones |= 1u16 << i;
                    force_zones |= force_bits << (3 * i);
                }
                out[0] = EffectOpcode::Feedback as u8;
                out[1] = (active_zones & 0xFF) as u8;
                out[2] = ((active_zones >> 8) & 0xFF) as u8;
                out[3] = (force_zones & 0xFF) as u8;
                out[4] = ((force_zones >> 8) & 0xFF) as u8;
                out[5] = ((force_zones >> 16) & 0xFF) as u8;
                out[6] = ((force_zones >> 24) & 0xFF) as u8;
            }
            TriggerEffect::SlopeFeedback {
                start_position,
                end_position,
                start_strength,
                end_strength,
            } => {
                let start_pos = start_position.min(8);
                let end_pos = end_position.clamp(start_pos + 1, 9);
                let s0 = start_strength.clamp(1, 8);
                let s1 = end_strength.clamp(1, 8);
                let mut strengths = [0u8; 10];
                let span = (end_pos - start_pos) as f32;
                let slope = (s1 as f32 - s0 as f32) / span;
                for i in start_pos..=end_pos {
                    let v = (s0 as f32 + slope * ((i - start_pos) as f32)).round();
                    strengths[i as usize] = v.clamp(1.0, 8.0) as u8;
                }
                return TriggerEffect::MultiplePositionFeedback { strengths }.encode();
            }
            TriggerEffect::MultiplePositionFeedback { strengths } => {
                let mut active_zones: u16 = 0;
                let mut force_zones: u32 = 0;
                for (i, &s) in strengths.iter().enumerate() {
                    let clamped = s.min(8);
                    if clamped > 0 {
                        let force_bits = ((clamped - 1) & 0x07) as u32;
                        active_zones |= 1u16 << i;
                        force_zones |= force_bits << (3 * i);
                    }
                }
                if active_zones == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                out[0] = EffectOpcode::Feedback as u8;
                out[1] = (active_zones & 0xFF) as u8;
                out[2] = ((active_zones >> 8) & 0xFF) as u8;
                out[3] = (force_zones & 0xFF) as u8;
                out[4] = ((force_zones >> 8) & 0xFF) as u8;
                out[5] = ((force_zones >> 16) & 0xFF) as u8;
                out[6] = ((force_zones >> 24) & 0xFF) as u8;
            }
            TriggerEffect::Weapon {
                start_position,
                end_position,
                strength,
            } => {
                let str_val = strength.min(8);
                if str_val == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let start = start_position.clamp(2, 7);
                let end = end_position.clamp(start + 1, 8);
                let zones: u16 = (1u16 << start) | (1u16 << end);
                out[0] = EffectOpcode::Weapon as u8;
                out[1] = (zones & 0xFF) as u8;
                out[2] = ((zones >> 8) & 0xFF) as u8;
                out[3] = (str_val - 1) & 0x07;
            }
            TriggerEffect::Vibration {
                position,
                amplitude,
                frequency,
            } => {
                let pos = position.min(9);
                let amp = amplitude.min(8);
                if amp == 0 || frequency == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let mut amplitudes = [0u8; 10];
                for slot in amplitudes.iter_mut().skip(pos as usize) {
                    *slot = amp;
                }
                return TriggerEffect::MultiplePositionVibration {
                    frequency,
                    amplitudes,
                }
                .encode();
            }
            TriggerEffect::MultiplePositionVibration {
                frequency,
                amplitudes,
            } => {
                if frequency == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let mut active_zones: u16 = 0;
                let mut strength_zones: u32 = 0;
                for (i, &a) in amplitudes.iter().enumerate() {
                    let clamped = a.min(8);
                    if clamped > 0 {
                        let bits = ((clamped - 1) & 0x07) as u32;
                        active_zones |= 1u16 << i;
                        strength_zones |= bits << (3 * i);
                    }
                }
                if active_zones == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                out[0] = EffectOpcode::Vibration as u8;
                out[1] = (active_zones & 0xFF) as u8;
                out[2] = ((active_zones >> 8) & 0xFF) as u8;
                out[3] = (strength_zones & 0xFF) as u8;
                out[4] = ((strength_zones >> 8) & 0xFF) as u8;
                out[5] = ((strength_zones >> 16) & 0xFF) as u8;
                out[6] = ((strength_zones >> 24) & 0xFF) as u8;
                out[7] = 0x00;
                out[8] = 0x00;
                out[9] = frequency;
                out[10] = 0x00;
            }
            TriggerEffect::Bow {
                start_position,
                end_position,
                strength,
                snap_force,
            } => {
                let start = start_position.min(7);
                let end = end_position.clamp(start + 1, 8);
                let str_val = strength.clamp(1, 8);
                let snap = snap_force.clamp(1, 8);
                let zones: u16 = (1u16 << start) | (1u16 << end);
                let force_pair = ((str_val - 1) & 0x07) | (((snap - 1) & 0x07) << 3);
                out[0] = EffectOpcode::Bow as u8;
                out[1] = (zones & 0xFF) as u8;
                out[2] = ((zones >> 8) & 0xFF) as u8;
                out[3] = force_pair;
            }
            TriggerEffect::Galloping {
                start_position,
                end_position,
                first_foot,
                second_foot,
                frequency,
            } => {
                if frequency == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let start = start_position.min(8);
                let end = end_position.clamp(start + 1, 9);
                let first = first_foot.min(6);
                let second = second_foot.clamp(first + 1, 7);
                let zones: u16 = (1u16 << start) | (1u16 << end);
                let time_and_ratio = (second & 0x07) | ((first & 0x07) << 3);
                out[0] = EffectOpcode::Galloping as u8;
                out[1] = (zones & 0xFF) as u8;
                out[2] = ((zones >> 8) & 0xFF) as u8;
                out[3] = time_and_ratio;
                out[4] = frequency;
            }
            TriggerEffect::Machine {
                start_position,
                end_position,
                amplitude_a,
                amplitude_b,
                frequency,
                period,
            } => {
                if frequency == 0 {
                    out[0] = EffectOpcode::Off as u8;
                    return out;
                }
                let start = start_position.clamp(1, 8);
                let end = end_position.clamp(start + 1, 9);
                let a = amplitude_a.min(7);
                let b = amplitude_b.min(7);
                let zones: u16 = (1u16 << start) | (1u16 << end);
                let strength_pair = (a & 0x07) | ((b & 0x07) << 3);
                out[0] = EffectOpcode::Machine as u8;
                out[1] = (zones & 0xFF) as u8;
                out[2] = ((zones >> 8) & 0xFF) as u8;
                out[3] = strength_pair;
                out[4] = frequency;
                out[5] = period;
            }
            TriggerEffect::Raw { bytes } => {
                out = bytes;
            }
        }
        out
    }

    /// Parse a clean JSON representation of a trigger effect.
    pub fn from_json(v: &JsonValue) -> Result<Self, String> {
        let mode = v
            .get_ci("mode")
            .and_then(|m| m.as_str())
            .ok_or_else(|| "missing string field 'mode'".to_string())?
            .trim()
            .to_ascii_lowercase();

        let u8_field = |name: &str, default: u8| -> u8 {
            v.get_ci(name).and_then(|x| x.as_u8()).unwrap_or(default)
        };

        match mode.as_str() {
            "off" | "normal" | "reset" | "none" => Ok(TriggerEffect::Off),
            "feedback" | "resistance" | "rigid" => Ok(TriggerEffect::Feedback {
                position: u8_field("position", 0),
                strength: u8_field("strength", 5),
            }),
            "slope_feedback" | "slope" => Ok(TriggerEffect::SlopeFeedback {
                start_position: u8_field("start_position", 0),
                end_position: u8_field("end_position", 9),
                start_strength: u8_field("start_strength", 1),
                end_strength: u8_field("end_strength", 8),
            }),
            "multi_feedback" | "multiple_position_feedback" => {
                let mut strengths = [0u8; 10];
                if let Some(arr) = v.get_ci("strengths").and_then(|x| x.as_array()) {
                    for (i, item) in arr.iter().take(10).enumerate() {
                        strengths[i] = item.as_u8().unwrap_or(0).min(8);
                    }
                }
                Ok(TriggerEffect::MultiplePositionFeedback { strengths })
            }
            "weapon" | "semi_auto" | "gun" => Ok(TriggerEffect::Weapon {
                start_position: u8_field("start_position", 2),
                end_position: u8_field("end_position", 6),
                strength: u8_field("strength", 8),
            }),
            "vibration" | "auto_gun" | "automatic" => Ok(TriggerEffect::Vibration {
                position: u8_field("position", 2),
                amplitude: u8_field("amplitude", 6),
                frequency: u8_field("frequency", 30),
            }),
            "multi_vibration" | "multiple_position_vibration" => {
                let mut amplitudes = [0u8; 10];
                if let Some(arr) = v.get_ci("amplitudes").and_then(|x| x.as_array()) {
                    for (i, item) in arr.iter().take(10).enumerate() {
                        amplitudes[i] = item.as_u8().unwrap_or(0).min(8);
                    }
                }
                Ok(TriggerEffect::MultiplePositionVibration {
                    frequency: u8_field("frequency", 30),
                    amplitudes,
                })
            }
            "bow" => Ok(TriggerEffect::Bow {
                start_position: u8_field("start_position", 1),
                end_position: u8_field("end_position", 6),
                strength: u8_field("strength", 6),
                snap_force: u8_field("snap_force", 6),
            }),
            "galloping" => Ok(TriggerEffect::Galloping {
                start_position: u8_field("start_position", 1),
                end_position: u8_field("end_position", 8),
                first_foot: u8_field("first_foot", 2),
                second_foot: u8_field("second_foot", 5),
                frequency: u8_field("frequency", 15),
            }),
            "machine" => Ok(TriggerEffect::Machine {
                start_position: u8_field("start_position", 1),
                end_position: u8_field("end_position", 9),
                amplitude_a: u8_field("amplitude_a", 5),
                amplitude_b: u8_field("amplitude_b", 7),
                frequency: u8_field("frequency", 40),
                period: u8_field("period", 5),
            }),
            "raw" => {
                let mut bytes = [0u8; 11];
                if let Some(arr) = v.get_ci("bytes").and_then(|x| x.as_array()) {
                    for (i, item) in arr.iter().take(11).enumerate() {
                        bytes[i] = item.as_u8().unwrap_or(0);
                    }
                } else {
                    return Err("raw mode requires 'bytes' array of up to 11 integers".to_string());
                }
                Ok(TriggerEffect::Raw { bytes })
            }
            other => Err(format!("unknown trigger mode '{other}'")),
        }
    }

    /// Serialize this effect to JSON including its encoded 11-byte hex preview.
    pub fn to_json(&self) -> String {
        let encoded = self.encode();
        let hex: Vec<String> = encoded.iter().map(|b| format!("{b:02X}")).collect();
        let hex_str = escape_json_str(&hex.join(" "));
        match *self {
            TriggerEffect::Off => {
                format!(r#"{{"mode":"off","encoded_hex":{hex_str}}}"#)
            }
            TriggerEffect::Feedback { position, strength } => format!(
                r#"{{"mode":"feedback","position":{position},"strength":{strength},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::SlopeFeedback {
                start_position,
                end_position,
                start_strength,
                end_strength,
            } => format!(
                r#"{{"mode":"slope_feedback","start_position":{start_position},"end_position":{end_position},"start_strength":{start_strength},"end_strength":{end_strength},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::MultiplePositionFeedback { strengths } => {
                let arr: Vec<String> = strengths.iter().map(|x| x.to_string()).collect();
                format!(
                    r#"{{"mode":"multi_feedback","strengths":[{}],"encoded_hex":{hex_str}}}"#,
                    arr.join(",")
                )
            }
            TriggerEffect::Weapon {
                start_position,
                end_position,
                strength,
            } => format!(
                r#"{{"mode":"weapon","start_position":{start_position},"end_position":{end_position},"strength":{strength},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::Vibration {
                position,
                amplitude,
                frequency,
            } => format!(
                r#"{{"mode":"vibration","position":{position},"amplitude":{amplitude},"frequency":{frequency},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::MultiplePositionVibration {
                frequency,
                amplitudes,
            } => {
                let arr: Vec<String> = amplitudes.iter().map(|x| x.to_string()).collect();
                format!(
                    r#"{{"mode":"multi_vibration","frequency":{frequency},"amplitudes":[{}],"encoded_hex":{hex_str}}}"#,
                    arr.join(",")
                )
            }
            TriggerEffect::Bow {
                start_position,
                end_position,
                strength,
                snap_force,
            } => format!(
                r#"{{"mode":"bow","start_position":{start_position},"end_position":{end_position},"strength":{strength},"snap_force":{snap_force},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::Galloping {
                start_position,
                end_position,
                first_foot,
                second_foot,
                frequency,
            } => format!(
                r#"{{"mode":"galloping","start_position":{start_position},"end_position":{end_position},"first_foot":{first_foot},"second_foot":{second_foot},"frequency":{frequency},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::Machine {
                start_position,
                end_position,
                amplitude_a,
                amplitude_b,
                frequency,
                period,
            } => format!(
                r#"{{"mode":"machine","start_position":{start_position},"end_position":{end_position},"amplitude_a":{amplitude_a},"amplitude_b":{amplitude_b},"frequency":{frequency},"period":{period},"encoded_hex":{hex_str}}}"#
            ),
            TriggerEffect::Raw { bytes } => {
                let arr: Vec<String> = bytes.iter().map(|x| x.to_string()).collect();
                format!(
                    r#"{{"mode":"raw","bytes":[{}],"encoded_hex":{hex_str}}}"#,
                    arr.join(",")
                )
            }
        }
    }

    /// Built-in VR presets for quick testing.
    pub fn preset(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "off" | "reset" => Some(TriggerEffect::Off),
            "pistol" | "pistol_9mm" => Some(TriggerEffect::Weapon {
                start_position: 2,
                end_position: 5,
                strength: 6,
            }),
            "shotgun" | "heavy_rifle" => Some(TriggerEffect::Weapon {
                start_position: 3,
                end_position: 7,
                strength: 8,
            }),
            "rifle_auto" | "smg" | "machine_gun" => Some(TriggerEffect::Vibration {
                position: 2,
                amplitude: 7,
                frequency: 28,
            }),
            "bow" | "archery" => Some(TriggerEffect::Bow {
                start_position: 1,
                end_position: 7,
                strength: 7,
                snap_force: 7,
            }),
            "chainsaw" | "drill" => Some(TriggerEffect::Machine {
                start_position: 1,
                end_position: 9,
                amplitude_a: 6,
                amplitude_b: 7,
                frequency: 55,
                period: 4,
            }),
            "heavy_resistance" | "grip" => Some(TriggerEffect::SlopeFeedback {
                start_position: 1,
                end_position: 9,
                start_strength: 2,
                end_strength: 8,
            }),
            "soft_wall" => Some(TriggerEffect::Feedback {
                position: 4,
                strength: 5,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_off() {
        let b = TriggerEffect::Off.encode();
        assert_eq!(b, [0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn encode_weapon() {
        let b = TriggerEffect::Weapon {
            start_position: 2,
            end_position: 6,
            strength: 8,
        }
        .encode();
        // (1<<2) | (1<<6) = 4 + 64 = 68 = 0x44, strength-1 = 7
        assert_eq!(b[0], 0x25);
        assert_eq!(b[1], 0x44);
        assert_eq!(b[2], 0x00);
        assert_eq!(b[3], 0x07);
    }

    #[test]
    fn encode_feedback_all_zones() {
        let b = TriggerEffect::Feedback {
            position: 0,
            strength: 8,
        }
        .encode();
        assert_eq!(b[0], 0x21);
        // 10 bits set: 0x03FF
        assert_eq!(b[1], 0xFF);
        assert_eq!(b[2], 0x03);
        // 10 zones * 3 bits of 0b111 = 30 bits all 1s = 0x3FFF_FFFF
        assert_eq!(b[3], 0xFF);
        assert_eq!(b[4], 0xFF);
        assert_eq!(b[5], 0xFF);
        assert_eq!(b[6], 0x3F);
    }

    #[test]
    fn encode_vibration_frequency_slot() {
        let b = TriggerEffect::Vibration {
            position: 3,
            amplitude: 6,
            frequency: 45,
        }
        .encode();
        assert_eq!(b[0], 0x26);
        assert_eq!(b[9], 45);
    }
}
