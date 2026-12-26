//! The MAC's stop request and its release, without power save.

use oer_portable_machine_mmio::{Fence, Placement};

use oer_portable_time_contracts_settle::SettleLimit;

use super::Mac;
use crate::registers::control::{PowerSaveTxBlock, TxBlockStopRequestHigh};

/// How long the MAC's stop request is held before the block's reset, or
/// before its activity is read.
///
/// SOURCE(esp32s31): complete pinned `libpp.a[hal_mac.o]::hal_mac_deinit`, its wait
/// after the stop request; run 230/3a (the vendor's order: the walker's
/// edge, the stop request and 20 µs, then `RST_WIFIMAC`).
pub const MAC_STOP_HOLD: SettleLimit = SettleLimit::constant::<20>();

impl<P: Placement> Mac<P> {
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
