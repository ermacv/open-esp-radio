//! The MAC's stop request and its release, without power save, the MAC's activity, and its queues'
//! block for power save.

use oer_portable_machine_mmio::{Fence, Placement};

use oer_portable_time_contracts_settle::SettleLimit;

use oer_portable_values_bounded::bits::U32;

use super::Mac;
use crate::registers::control::{PowerSaveTxBlock, TxBlockStopRequestHigh};

/// How long the MAC's stop request is held before the block's reset, or
/// before its activity is read.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its wait
/// after the stop request; run 230/3a (the vendor's order: the walker's
/// edge, the stop request and 20 µs, then `RST_WIFIMAC`).
pub const MAC_STOP_HOLD: SettleLimit = SettleLimit::constant::<20>();

/// The MAC's activity as `CONTROL` reports it: zero once the MAC is idle.
/// What its bits mean apart is not established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacActivity(U32<3>);

impl MacActivity {
    /// Whether the MAC is idle.
    pub fn is_idle(self) -> bool {
        self.0.get() == 0
    }

    /// The field's number, for a record.
    pub fn number(self) -> u8 {
        self.0.to_u8()
    }
}

impl<P: Placement> Mac<P> {
    /// Block or unblock the TX queues for station power management.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp[pm.o]::pm_coex_go_to_sleep` and
    /// `pm_coex_schm_process` set bits 19:17 at `0x2010_4cac`, and
    /// `hal_pm_unblock_txq` clears them, each through one fresh-read RMW.
    pub fn set_power_save_tx_block(&mut self, block: PowerSaveTxBlock) {
        self.control.modify_control(|w| {
            w.set_power_save_tx_block(block);
        });
        self.control.order(Fence::All);
    }

    /// The MAC's activity field, which the vendor's stop polls to zero.
    pub fn mac_activity(&self) -> MacActivity {
        MacActivity(self.control.read_control().active_state())
    }

    /// The MAC's activity field, which the vendor's stop polls to zero.
    pub fn activity(&self) -> MacActivity {
        MacActivity(self.control.read_control().active_state())
    }

    /// Ask the MAC to stop, the complete `WIFI_PS_NONE` request: for a quiet
    /// around a channel's tune, and for the stop before the block's reset.
    ///
    /// SOURCE(esp32s31): `BLOB_LIBPP_MAC_CHANNEL_SWITCH`, specifically complete
    /// `libpp[hal_mac.o]::hal_mac_deinit`, and the exact transcription retained in
    /// `PROMOTED_CHANNEL_SWITCH`. With the all-ones no-power-save retention
    /// mask the vendor leaf sets bit 12 and bits 23:16 in one RMW.
    pub fn request_stop_without_power_save(&mut self) {
        self.control.modify_control(|w| {
            w.set_no_retention_stop_request()
                .set_tx_block_stop_request_low()
                .set_power_save_tx_block(PowerSaveTxBlock::Blocked)
                .set_tx_block_stop_request_high(TxBlockStopRequestHigh::StopAll.into());
        });
        self.control.order(Fence::All);
    }

    /// Clear the no-power-save stop request.
    pub fn release_stop_without_power_save(&mut self) {
        self.control.modify_control(|w| {
            w.clear_no_retention_stop_request()
                .clear_tx_block_stop_request_low()
                .set_power_save_tx_block(PowerSaveTxBlock::Run)
                .set_tx_block_stop_request_high(TxBlockStopRequestHigh::Run.into());
        });
        self.control.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
