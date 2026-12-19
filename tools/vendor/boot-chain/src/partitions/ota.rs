//! The meaning of the OTA data partition: which application slot the
//! second stage boots. The first entry holds the sequence number, an
//! erased label, the image state and the CRC-32 of the sequence number;
//! the second stage boots slot (sequence - 1) modulo the number of slots.

use alloc::{vec, vec::Vec};

/// The entry's state of a valid image.
const VALID: u32 = 2;

/// The bytes of the entry's erased label.
const LABEL_BYTES: usize = 20;

/// The bytes of the entry: its sequence number, label, state and CRC-32.
pub(super) const ENTRY_BYTES: u32 = 32;

/// The OTA data of `bytes` bytes that makes the second stage boot
/// application slot `slot` (0 for `ota_0`, 1 for `ota_1`): its sequence
/// number is the slot plus one; the rest of the partition is erased. The
/// table refused a partition too small for the entry.
pub(super) fn selection(slot: u8, bytes: usize) -> Vec<u8> {
    let sequence = u32::from(slot).saturating_add(1);
    let entry = sequence
        .to_le_bytes()
        .into_iter()
        .chain([0xff; LABEL_BYTES])
        .chain(VALID.to_le_bytes())
        .chain(crc32(&sequence.to_le_bytes()).to_le_bytes());
    let mut image = vec![0xff; bytes];
    for (place, byte) in image.iter_mut().zip(entry) {
        *place = byte;
    }
    image
}

/// The entry's CRC-32 of `bytes`, as the second stage checks it.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    crc ^ u32::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(image: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(image[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn the_ota_0_selection_is_a_valid_entry() {
        let image = selection(0, 0x2000);
        assert_eq!(image.len(), 0x2000);
        assert_eq!(word(&image, 0), 1);
        assert!(image[4..24].iter().all(|byte| *byte == 0xff));
        assert_eq!(word(&image, 24), 2);
        assert_eq!(word(&image, 28), crc32(&1_u32.to_le_bytes()));
        assert!(image[32..].iter().all(|byte| *byte == 0xff));
    }

    #[test]
    fn the_second_slot_is_selected_by_the_next_sequence_number() {
        let image = selection(1, 0x2000);
        assert_eq!(word(&image, 0), 2);
        assert_eq!(word(&image, 28), crc32(&2_u32.to_le_bytes()));
    }
}
