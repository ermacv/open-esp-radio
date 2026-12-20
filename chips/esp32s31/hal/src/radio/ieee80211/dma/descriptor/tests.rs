//! The words built through the generated layout are the words this crate
//! published with hand-written masks before it, among them the images the W1
//! SOURCE: HIL_W1_RX_WALKER_2026_10_18 in registers/evidence/hil-open.toml.

use super::*;
use oer_portable_mmio::LayoutWord;

/// `0xc043_0680`: the stand's LAST image at exhaustion, owner and done set,
/// the received length 268 in a 1664-byte buffer.
fn last_at_exhaustion() -> WifiRxDmaDescriptorControl {
    WifiRxDmaDescriptorControl::ZERO
        .with_owner()
        .with_rx_done()
        .with_length(DescriptorBytes::constant::<268>())
        .with_size(DescriptorBytes::constant::<1664>())
}

/// `0x4043_0680`: the same image with the owner clear.
fn done_without_owner() -> WifiRxDmaDescriptorControl {
    WifiRxDmaDescriptorControl::ZERO
        .with_rx_done()
        .with_length(DescriptorBytes::constant::<268>())
        .with_size(DescriptorBytes::constant::<1664>())
}

#[test]
fn an_armed_rx_word_is_the_stand_s_armed_image() {
    // Size = length = 1664, owner set, bits 30 and 29 clear.
    assert_eq!(
        rx_armed_word(1664).map(|word0| word0.word()),
        Some(0x81a0_0680)
    );
    assert_eq!(
        rx_armed_word(16).map(|word0| word0.word()),
        Some(0x8004_0010)
    );
    assert_eq!(rx_armed_word(0), None);
    assert_eq!(rx_armed_word(0x4000), None);
    assert_eq!(
        rx_armed_word(0x3fff).map(|word0| word0.word()),
        Some(0x8fff_ffff)
    );
}

#[test]
fn detaching_clears_only_the_owner_bit() {
    // The stand's LAST image at exhaustion and its detached form.
    assert_eq!(rx_detached_word(last_at_exhaustion()).word(), 0x4043_0680);
    assert_eq!(rx_detached_word(done_without_owner()).word(), 0x4043_0680);
}

#[test]
fn rearming_restores_the_armed_image_and_keeps_unrelated_bits() {
    assert_eq!(
        rx_rearm_word(last_at_exhaustion()).map(|word0| word0.word()),
        Some(0x81a0_0680)
    );
    assert_eq!(
        rx_rearm_word(done_without_owner()).map(|word0| word0.word()),
        Some(0x81a0_0680)
    );
    // SOSF (bit 29) is cleared, OFFSET (bit 28) kept.
    let first_with_offset = last_at_exhaustion().with_sosf().with_offset();
    assert_eq!(
        rx_rearm_word(first_with_offset).map(|word0| word0.word()),
        Some(0x91a0_0680)
    );
    // A buffer of no bytes cannot be armed again.
    let empty_buffer = WifiRxDmaDescriptorControl::ZERO
        .with_owner()
        .with_rx_done()
        .with_length(DescriptorBytes::constant::<268>())
        .with_size(DescriptorBytes::constant::<0>());
    assert_eq!(rx_rearm_word(empty_buffer), None);
}

#[test]
fn a_completed_word_carries_the_received_length_and_the_terminal_bit() {
    let armed = rx_armed_word(1664).expect("fits");
    assert_eq!(
        rx_completed_word(armed, 268, true).map(|word0| word0.word()),
        Some(0xc043_0680)
    );
    assert_eq!(
        rx_completed_word(armed, 268, false).map(|word0| word0.word()),
        Some(0x8043_0680)
    );
    assert_eq!(rx_completed_word(armed, 0x4000, true), None);
}

#[test]
fn a_tx_word_is_size_length_last_and_owned() {
    assert_eq!(
        tx_owned_word(512, 123).map(|word0| word0.word()),
        Some(0xc01e_c200)
    );
    assert_eq!(
        tx_owned_word(1664, 1664).map(|word0| word0.word()),
        Some(0xc1a0_0680)
    );
    assert_eq!(tx_owned_word(64, 65), None);
    assert_eq!(tx_owned_word(64, 0), None);
    assert_eq!(tx_owned_word(0x4000, 1), None);
    assert_eq!(
        tx_owned_word(512, 123).map(|word0| word0.without_tx_last().word()),
        Some(0x801e_c200)
    );
}

#[test]
fn the_mpdu_length_bound_is_the_length_field_width() {
    let bound = u16::try_from(MAX_ENCODED_MPDU_LEN).unwrap_or(u16::MAX);
    assert!(DescriptorBytes::new(bound).is_ok());
    assert!(DescriptorBytes::new(bound + 1).is_err());
}

#[test]
fn a_cursor_names_a_ring_descriptor_by_its_low_address_bits() {
    // A ring base above the 20 cursor bits: only the low bits are held.
    let base = 0x2f0c_0000_u32 + 0x1230;
    let low = |index: u32| {
        (base + index * DESCRIPTOR_BYTES)
            & crate::radio::ieee80211::registers::WifiDescriptorAddressLow::MAX
    };
    assert_eq!(cursor_ring_index(low(0), base, 4), Some(0));
    assert_eq!(cursor_ring_index(low(3), base, 4), Some(3));
    assert_eq!(cursor_ring_index(low(4), base, 4), None);
    assert_eq!(cursor_ring_index(low(1) + 1, base, 4), None);
}

#[test]
fn a_descriptor_address_names_a_ring_index_only_inside_the_ring() {
    let base = 0x2f0c_1230_u32;
    assert_eq!(
        descriptor_ring_index(base + 2 * DESCRIPTOR_BYTES, base, 4),
        Some(2)
    );
    assert_eq!(
        descriptor_ring_index(base + 4 * DESCRIPTOR_BYTES, base, 4),
        None
    );
    assert_eq!(
        descriptor_ring_index(base - DESCRIPTOR_BYTES, base, 4),
        None
    );
    assert_eq!(descriptor_ring_index(base + 1, base, 4), None);
}

/// A count wider than sixteen bits whose low bits fit the field: 0x1_0000
/// above a count every word below takes.
const WIDE: u32 = 0x1_0000 + 64;

#[test]
fn an_armed_rx_word_refuses_a_capacity_wider_than_sixteen_bits() {
    assert!(rx_armed_word(64).is_some());
    assert_eq!(rx_armed_word(WIDE), None);
}

#[test]
fn a_rearmed_rx_word_takes_its_capacity_from_the_word_and_refuses_a_zero_size() {
    // The capacity is the word's own size field, fourteen bits: a wider
    // count cannot reach it. A word with no size has nothing to rearm to.
    let armed = rx_armed_word(64).expect("a capacity the field holds");
    assert!(rx_rearm_word(armed).is_some());
    assert_eq!(
        rx_rearm_word(WifiRxDmaDescriptorControl::ZERO.with_owner()),
        None
    );
}

#[test]
fn a_completed_rx_word_refuses_a_length_wider_than_sixteen_bits() {
    let armed = rx_armed_word(1600).expect("a capacity the field holds");
    assert!(rx_completed_word(armed, 64, true).is_some());
    assert_eq!(rx_completed_word(armed, WIDE, true), None);
}

#[test]
fn a_tx_word_refuses_a_capacity_or_a_length_wider_than_sixteen_bits() {
    assert!(tx_owned_word(1600, 64).is_some());
    // The capacity's low bits (64) would hold a transfer of 32.
    assert_eq!(tx_owned_word(WIDE, 32), None);
    assert_eq!(tx_owned_word(1600, WIDE), None);
}
