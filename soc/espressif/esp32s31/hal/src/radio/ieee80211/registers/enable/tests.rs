//! The hold of the MAC through its configuration and its core's opening,
//! against the generated accessors with literal values, over words of zeros and
//! of ones.

use oer_ip_espressif_wifi_mac_block::registers::{
    control::{PowerSaveTxBlock, TxBlockStopRequestHigh},
    core_enable_control::Bits4_7Opaque,
};
use oer_portable_machine_mmio::Fence;
use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};

use crate::radio::ieee80211::registers::WifiRadioRegisters;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::phy::registers::journal::{JournalPlacement, RadioMemories};

type Log = JournalLog<AsWritten, Unmarked>;
type Registers<'l> = WifiRadioRegisters<JournalPlacement<'l, AsWritten, Unmarked>>;

/// `operation` makes the accesses `expected` makes, in its order.
fn same(operation: fn(&mut Registers<'_>), expected: fn(&mut Registers<'_>)) {
    for fill in [0, u32::MAX] {
        let over = |log: &mut Log, run: fn(&mut Registers<'_>)| {
            let memories = RadioMemories::new(log, fill);
            with_mac(&*log, memories, run).expect("each memory holds its block's window");
        };
        let parted = compare_runs(
            || AsWritten,
            |log| over(log, operation),
            |log| over(log, expected),
        );
        assert_eq!(parted, None, "over {fill:#x}");
    }
}

#[test]
fn the_hold_closes_the_gates_then_asks_for_the_stop() {
    same(
        |registers| registers.hold_mac_runtime(),
        |registers| {
            registers
                .mac
                .wifi_mac_core_enable
                .modify_core_enable_control(|w| {
                    w.set_bits_4_7_opaque(Bits4_7Opaque::Disabled);
                });
            registers.mac.wifi_mac_core_enable.order(Fence::All);
            registers.mac.wifi_mac_control.modify_control(|w| {
                w.set_no_retention_stop_request()
                    .set_tx_block_stop_request_low()
                    .set_power_save_tx_block(PowerSaveTxBlock::Blocked)
                    .set_tx_block_stop_request_high(TxBlockStopRequestHigh::StopAll.into());
            });
            registers.mac.wifi_mac_control.order(Fence::All);
        },
    );
}

/// The opening is of the core alone: the stop stands until the MAC's release.
#[test]
fn the_opening_opens_the_gates_alone() {
    same(
        |registers| registers.prepare_mac_runtime(),
        |registers| {
            registers
                .mac
                .wifi_mac_core_enable
                .modify_core_enable_control(|w| {
                    w.set_bits_4_7_opaque(Bits4_7Opaque::Enabled);
                });
            registers.mac.wifi_mac_core_enable.order(Fence::All);
        },
    );
}
