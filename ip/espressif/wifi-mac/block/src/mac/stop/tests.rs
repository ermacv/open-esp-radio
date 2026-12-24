//! The stop request and its release.

use oer_portable_machine_mmio::Fence;

use crate::mac::tests::same;
use crate::registers::control::{PowerSaveTxBlock, TxBlockStopRequestHigh};

#[test]
fn the_request_sets_its_lanes_in_one_store_and_orders_it() {
    same(
        |mac| mac.request_stop_without_power_save(),
        |mac| {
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

#[test]
fn the_release_clears_the_same_lanes_in_one_store_and_orders_it() {
    same(
        |mac| mac.release_stop_without_power_save(),
        |mac| {
            mac.control.modify_control(|w| {
                w.clear_no_retention_stop_request()
                    .clear_tx_block_stop_request_low()
                    .set_power_save_tx_block(PowerSaveTxBlock::Run)
                    .set_tx_block_stop_request_high(TxBlockStopRequestHigh::Run.into());
            });
            mac.control.order(Fence::All);
        },
    );
}
