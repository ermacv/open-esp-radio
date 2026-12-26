//! The RX walker's register operations over host memory: what each writes
//! and what it keeps.

use std::{vec, vec::Vec};

use oer_portable_machine_mmio::Host;

use oer_portable_memory_dma::DmaWindowAddress;
use oer_portable_values_bounded::bits::U32;

use super::{Limits, ReceiveWalker};
use crate::receive::tests::Memory;
use crate::registers::{self, RxDma};

/// The block's words in host memory.
struct Words(Vec<u32>);

impl Words {
    fn filled(fill: u32) -> Self {
        Self(vec![fill; registers::SIZE.div_ceil(4)])
    }

    fn walker(&mut self) -> ReceiveWalker<Host<'_>> {
        ReceiveWalker::new(RxDma::host(&mut self.0).expect("the block's words"))
    }

    /// How many words are another than in `before`.
    fn changed(&self, before: u32) -> usize {
        self.0.iter().filter(|word| **word != before).count()
    }
}

/// A memory pattern with every opaque field set, so a kept bit shows.
const FILL: u32 = 0xa5a5_a5a5;

/// The limits round a table and buffers of these first and last addresses.
fn round(table: [u32; 2], buffers: [u32; 2]) -> Limits {
    let [table, buffers] = [table, buffers].map(|ends| ends.map(DmaWindowAddress::<Memory>::model));
    Limits::round(table, buffers)
}

/// Whichever of the two lies first, both lie within, and not an octet beside them.
#[test]
fn the_limits_are_round_the_table_and_the_buffers_whichever_lies_first() {
    let (low, high) = ([0x2f00_0010, 0x2f00_00c4], [0x2f07_0000, 0x2f07_ffff]);
    let expected = Limits {
        first: U32::constant::<0x10>(),
        last: U32::constant::<0x7_ffff>(),
    };
    assert_eq!(round(low, high), expected);
    assert_eq!(round(high, low), expected);
}

#[test]
fn the_buffer_prefix_publishes_its_geometry_and_the_window_prefix_only() {
    let mut words = Words::filled(FILL);
    {
        let mut walker = words.walker();
        walker.initialize_mac_rx_buffer_prefix::<Memory>(round(
            [0x2f00_70d4, 0x2f00_7188],
            [0x2f00_7194, 0x2f00_9193],
        ));
        let dma = &walker.0;
        assert_eq!(
            dma.read_rx_descriptor_upper_limit().offset().get(),
            0x9193,
            "the buffers' last octet"
        );
        assert_eq!(dma.read_rx_descriptor_lower_limit().offset().get(), 0x70d4);
        assert_eq!(dma.read_word_007c_opaque().rx_control_buffer_offset(), 0);
        assert_eq!(
            dma.read_word_007c_opaque().bit_28_opaque(),
            FILL & (1 << 28) != 0,
            "bit 28 kept"
        );
        assert_eq!(
            dma.read_rx_descriptor_high_window().address_high().get(),
            0x2f0
        );
    }
    // Four words change, all in the walker's part, and its control and
    // descriptor words keep their value.
    assert_eq!(words.changed(FILL), 4);
}

#[test]
fn the_descriptor_base_takes_the_typed_reference_whole() {
    let mut words = Words::filled(FILL);
    let mut walker = words.walker();
    let head =
        oer_portable_memory_dma::DmaRef::<registers::layouts::WifiRxDmaDescriptor<Memory>>::model(
            0x2f00_1240,
        );
    walker.write_mac_rx_descriptor_base(head);
    assert_eq!(
        walker.0.read_rx_descriptor_base().address(),
        head.address().get()
    );
}

#[test]
fn the_doorbell_sets_only_its_request_and_reads_back_pending() {
    let mut words = Words::filled(0);
    let mut walker = words.walker();
    assert!(!walker.mac_rx_reload_pending());
    walker.request_mac_rx_descriptor_reload();
    // Host memory does not clear the doorbell as the hardware does.
    assert!(walker.mac_rx_reload_pending());
    let control = walker.0.read_rx_control();
    assert_eq!(
        control.walker_enable(),
        crate::registers::rx_control::WalkerEnable::Disabled
    );
    assert!(!control.timestamp_use_tsf());
    assert_eq!(control.beacon_memory_address_map(), 0);
    assert_eq!(control.bits_10_16_opaque().get(), 0);
    assert!(!control.abort_frames_from_trans_bssid());
    assert_eq!(control.bits_18_26_opaque().get(), 0);
}

#[test]
fn the_walker_enable_edges_keep_every_other_control_bit() {
    let mut words = Words::filled(0);
    {
        let mut walker = words.walker();
        walker.publish_mac_rx_walker_enable();
        walker.0.modify_rx_control(|w| {
            w.set_rxbuf_reload_use_hw_beacon_enable();
        });
    }
    let control = words.walker().0.read_rx_control();
    assert!(
        (control.walker_enable() == crate::registers::rx_control::WalkerEnable::Enabled)
            && control.rxbuf_reload_use_hw_beacon_enable()
    );
    assert!(!control.append_descriptor_reload());
    assert_eq!(words.changed(0), 1);

    let mut walker = words.walker();
    walker.clear_mac_rx_walker_enable();
    let control = walker.0.read_rx_control();
    assert!(
        !(control.walker_enable() == crate::registers::rx_control::WalkerEnable::Enabled)
            && control.rxbuf_reload_use_hw_beacon_enable()
    );
}

#[test]
fn the_next_descriptor_observation_keeps_the_complete_word_zero_predicate() {
    let mut words = Words::filled(0);
    let walker = words.walker();
    let next = walker.mac_rx_next_descriptor();
    assert!(next.is_zero() && !next.has_unknown_upper_state());

    let mut words = Words::filled(u32::MAX);
    let walker = words.walker();
    let next = walker.mac_rx_next_descriptor();
    assert!(!next.is_zero() && next.has_unknown_upper_state());
    assert_eq!(next.address_low(), 0x000f_ffff);
    assert_eq!(walker.mac_rx_last_descriptor_low(), 0x000f_ffff);

    // Either part alone is not zero.
    for (word, upper) in [(0x000f_ffff, false), (0xfff0_0000, true)] {
        let mut words = Words::filled(word);
        let next = words.walker().mac_rx_next_descriptor();
        assert!(!next.is_zero(), "{word:#x}");
        assert_eq!(next.has_unknown_upper_state(), upper, "{word:#x}");
    }
}
