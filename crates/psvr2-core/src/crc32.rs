//! IEEE 802.3 CRC-32 with Sony Bluetooth HID output report seed (`0xA2`).

const CRC32_POLY: u32 = 0xEDB8_8320;
const BT_OUTPUT_SEED: u8 = 0xA2;

const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ CRC32_POLY;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

static CRC32_TABLE: [u32; 256] = make_crc_table();

/// Standard IEEE 802.3 CRC-32 update step.
#[inline]
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        let idx = ((crc ^ (b as u32)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    crc
}

/// Computes the Sony PlayStation Bluetooth HID output report CRC-32.
///
/// The checksum is standard IEEE 802.3 CRC-32 computed over `[0xA2]` followed
/// by the report bytes preceding the 4-byte CRC trailer (first 74 bytes of
/// the 78-byte `0x31` report).
pub fn crc32_bt_output(report_without_crc: &[u8]) -> u32 {
    let crc = crc32_update(0xFFFF_FFFF, &[BT_OUTPUT_SEED]);
    let crc = crc32_update(crc, report_without_crc);
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_ieee_check_value() {
        let crc = !crc32_update(0xFFFF_FFFF, b"123456789");
        assert_eq!(crc, 0xCBF4_3926);
    }

    #[test]
    fn bt_seed_differs_from_unseeded() {
        let payload = [0x31u8; 74];
        let seeded = crc32_bt_output(&payload);
        let unseeded = !crc32_update(0xFFFF_FFFF, &payload);
        assert_ne!(seeded, unseeded);

        // Verify manually prepending 0xA2 produces the exact same result.
        let mut combined = Vec::with_capacity(75);
        combined.push(0xA2);
        combined.extend_from_slice(&payload);
        assert_eq!(seeded, !crc32_update(0xFFFF_FFFF, &combined));
    }
}
