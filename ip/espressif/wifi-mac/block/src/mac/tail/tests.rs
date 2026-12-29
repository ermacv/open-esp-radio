//! The MAC's edges of the tail.

use crate::mac::tests::same;
use crate::registers::rx_csi_control::{Bits0_7Opaque, RxUnitsPerInterrupt};

#[test]
fn the_tail_repeats_the_prefix_s_edge_then_sets_two_octets_apart() {
    same(
        |mac| mac.init_tail(RxUnitsPerInterrupt::Eight),
        |mac| {
            mac.words.modify_txrx_prefix_feature_edges(|w| {
                w.set_bit_28_opaque();
            });
            mac.words.modify_rx_csi_control(|w| {
                w.set_bits_0_7_opaque(Bits0_7Opaque::Initialized);
            });
            mac.words.modify_rx_csi_control(|w| {
                w.set_rx_units_per_interrupt(RxUnitsPerInterrupt::Eight);
            });
        },
    );
}
