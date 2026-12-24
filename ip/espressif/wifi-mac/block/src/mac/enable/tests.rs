//! The hold of the MAC through its configuration and its core's opening.

use oer_portable_machine_mmio::Fence;

use crate::mac::tests::same;
use crate::registers::{
    control::{PowerSaveTxBlock, TxBlockStopRequestHigh},
    core_enable_control::Bits4_7Opaque,
};

#[test]
fn the_hold_closes_the_gates_then_asks_for_the_stop() {
    same(
        |mac| mac.hold(),
        |mac| {
            mac.core_enable.modify_core_enable_control(|w| {
                w.set_bits_4_7_opaque(Bits4_7Opaque::Disabled);
            });
            mac.core_enable.order(Fence::All);
            mac.control.modify_control(|w| {
                w.set_no_retention_stop_request()
                    .set_tx_block_stop_request_low()
                    .set_power_save_tx_block(PowerSaveTxBlock::Blocked)
                    .set_tx_block_stop_request_high(TxBlockStopRequestHigh::StopAll.into());
            });
            mac.control.order(Fence::All);
        },
    );
}

/// The opening is of the core alone: the stop stands until the MAC's release.
#[test]
fn the_opening_opens_the_gates_alone() {
    same(
        |mac| mac.open_core(),
        |mac| {
            mac.core_enable.modify_core_enable_control(|w| {
                w.set_bits_4_7_opaque(Bits4_7Opaque::Enabled);
            });
            mac.core_enable.order(Fence::All);
        },
    );
}
