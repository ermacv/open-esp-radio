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
fn a_cursor_names_a_ring_descriptor_by_its_low_address_bits() {
    // A ring base above the 20 cursor bits: only the low bits are held.
    let base = 0x2f0c_0000_u32 + 0x1230;
    let low = |index: u32| {
        (base + index * WifiRxDmaDescriptor::<Memory>::SIZE as u32)
            & rx_last_descriptor::ADDRESS_LOW_MAX
    };
    let at = |low| cursor_ring_index::<Memory, 4>(low, base).map(Index::get);
    assert_eq!(at(low(0)), Some(0));
    assert_eq!(at(low(3)), Some(3));
    assert_eq!(at(low(4)), None);
    assert_eq!(at(low(1) + 1), None);
}

/// A count wider than sixteen bits whose low bits fit the field: 0x1_0000
/// above a count every word below takes.
const WIDE: usize = 0x1_0000 + 64;

#[test]
fn an_armed_rx_word_refuses_a_capacity_wider_than_sixteen_bits() {
    assert!(rx_armed_word(64).is_some());
    assert_eq!(rx_armed_word(WIDE), None);
}

#[test]
fn a_completed_rx_word_refuses_a_length_wider_than_sixteen_bits() {
    let armed = rx_armed_word(1600).expect("a capacity the field holds");
    assert!(rx_completed_word(armed, 64, true).is_some());
    assert_eq!(rx_completed_word(armed, WIDE, true), None);
}
