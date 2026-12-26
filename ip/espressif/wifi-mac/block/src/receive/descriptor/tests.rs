//! The words built through the generated layout are the words this crate
//! published with hand-written masks before it, among them the images the W1
//! SOURCE: HIL_W1_RX_WALKER_2026_10_18 in the unit's facts/sources.toml.

use super::*;
use crate::receive::tests::Memory;
use oer_portable_machine_mmio::LayoutWord;

/// What the ring's tests read of a descriptor besides its control word.
impl<M: DmaWindow> RxDescriptor<'_, M> {
    pub(in crate::receive) fn buffer_address(self) -> u32 {
        self.0.buffer().read().address()
    }

    pub(in crate::receive) fn next_address(self) -> u32 {
        self.0.next().read().address()
    }
}

#[test]
fn an_armed_rx_word_is_the_stand_s_armed_image() {
    // Size = length = 1664, owner set, bits 30 and 29 clear.
    assert_eq!(
        rx_armed_word(DescriptorBytes::constant::<1664>()).word(),
        0x81a0_0680
    );
    assert_eq!(
        rx_armed_word(DescriptorBytes::constant::<16>()).word(),
        0x8004_0010
    );
    assert_eq!(rx_armed_word(DescriptorBytes::ONES).word(), 0x8fff_ffff);
}

#[test]
fn a_completed_word_carries_the_received_length_and_the_terminal_bit() {
    let armed = rx_armed_word(DescriptorBytes::constant::<1664>());
    let length = DescriptorBytes::constant::<268>();
    assert_eq!(rx_completed_word(armed, length, true).word(), 0xc043_0680);
    assert_eq!(rx_completed_word(armed, length, false).word(), 0x8043_0680);
}

#[test]
fn a_cursor_names_a_ring_descriptor_by_its_low_address_bits() {
    // A ring base above the 20 cursor bits: only the low bits are held.
    let base = 0x2f0c_0000_u32 + 0x1230;
    let low = |index: u32| base + index * WifiRxDmaDescriptor::<Memory>::SIZE as u32;
    let ring = DmaRef::<WifiRxDmaDescriptor<Memory>>::model(base).address();
    let at = |address| {
        cursor_ring_index::<Memory, 4>(AddressLow::field::<0>(address), ring).map(Index::get)
    };
    assert_eq!(at(low(0)), Some(0));
    assert_eq!(at(low(3)), Some(3));
    assert_eq!(at(low(4)), None);
    assert_eq!(at(low(1) + 1), None);
}

/// The first number past the field, and one whose sixteen low bits alone would fit it.
#[test]
fn a_count_the_field_does_not_hold_is_no_number_of_it() {
    for (bytes, held) in [
        (0x3fff, Some(DescriptorBytes::ONES)),
        (0x4000, None),
        (0x1_0040, None),
    ] {
        assert_eq!(descriptor_bytes(bytes), held, "{bytes:#x}");
    }
}
