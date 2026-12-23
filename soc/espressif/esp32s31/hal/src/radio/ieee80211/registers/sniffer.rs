//! The open promiscuous receive boundary.

use super::{MacPlacement, WifiRadioRegisters};
use oer_portable_machine_mmio::Fence;
use oer_portable_values_bounded::Index;

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Configure the complete working open promiscuous receive frontier.
    ///
    /// SOURCE: `OPEN_DRIVER_PROMISCUOUS_RX_FRONTIER`, complete
    /// `BLOB_LIBPP_HAL_SNIFFER_ENABLE`, and the register identity independently
    /// confirmed by `BLOB_LIBPP_HAL_SNIFFER_MISC`.
    pub fn configure_open_mac_promiscuous_receive(&mut self) {
        // Keep MAC_CONTROL intact: its stop request belongs to the runtime
        // lifecycle and is released only with a prepared, live walker.
        let filter = &mut self.mac.wifi_mac_rx_filter;
        let policy = Index::<4>::constant::<3>();
        // Every line below is a separate fresh-read RMW in the complete
        // hal_sniffer_enable leaf.
        filter.modify_policy(policy, |w| {
            w.set_auto_ack_disable(
                oer_ip_espressif_wifi_mac_block::registers::policy::AutoAckDisable::NoAutoAck,
            );
        });
        filter.modify_policy(policy, |w| {
            w.clear_dump_unicast_check_da();
        });
        filter.modify_policy(policy, |w| {
            w.clear_dump_unicast_check_bssid();
        });
        filter.modify_policy(policy, |w| {
            w.clear_dump_broadcast_check_bssid();
        });
        filter.modify_policy(policy, |w| {
            w.clear_abort_group();
        });
        filter.modify_policy(policy, |w| {
            w.clear_receive_unicast_check_bssid();
        });
        filter.modify_policy(policy, |w| {
            w.clear_receive_broadcast_check_bssid()
                .clear_receive_unicast_check_da();
        });

        // The open frontier enables all eight hardware-qualified miscellaneous
        // packet classes while preserving the other mode-dependent fields.
        filter.modify_misc_packet_policy(|w| {
            w.set_open_misc_packet_classes(0xff);
        });
        filter.order(Fence::All);
    }
}

#[cfg(test)]
mod tests;
