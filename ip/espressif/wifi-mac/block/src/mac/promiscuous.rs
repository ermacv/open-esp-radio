//! Promiscuous reception: receive policy three, which no interface has.

use oer_portable_machine_mmio::{Fence, Placement};
use oer_portable_values_bounded::Index;

use super::Mac;
use crate::registers::policy::{self, AutoAckDisable};

/// The receive policy of promiscuous reception.
const PROMISCUOUS: Index<{ policy::COUNT }> = Index::constant::<3>();

impl<P: Placement> Mac<P> {
    /// Receive every frame on the air, and answer none.
    ///
    /// The stop request of the MAC's control word is the run's, and stays.
    ///
    /// SOURCE: complete `BLOB_LIBPP_HAL_SNIFFER_ENABLE`, whose seven fresh-read
    /// RMWs these are; `OPEN_DRIVER_PROMISCUOUS_RX_FRONTIER` and
    /// `BLOB_LIBPP_HAL_SNIFFER_MISC` for the eight classes of miscellaneous
    /// packets, which leave the word's mode-dependent fields.
    pub fn open_promiscuous_receive(&mut self) {
        let filter = &mut self.rx_filter;
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_auto_ack_disable(AutoAckDisable::NoAutoAck);
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_dump_unicast_check_da();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_dump_unicast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_dump_broadcast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_abort_group();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_receive_unicast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.clear_receive_broadcast_check_bssid()
                .clear_receive_unicast_check_da();
        });
        filter.modify_misc_packet_policy(|w| {
            w.set_open_misc_packet_classes(0xff);
        });
        filter.order(Fence::All);
    }

    /// End promiscuous reception: the policy's filters and its automatic
    /// acknowledgement again.
    ///
    /// The vendor's function writes nothing of the miscellaneous packets, and so
    /// does this.
    ///
    /// SOURCE(esp32s31): complete pinned `libpp.a[hal_sniffer.o]::hal_sniffer_disable`,
    /// size `0x44`, whose seven fresh-read RMWs these are.
    pub fn close_promiscuous_receive(&mut self) {
        let filter = &mut self.rx_filter;
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_auto_ack_disable(AutoAckDisable::AutoAck);
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_dump_unicast_check_da();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_dump_unicast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_dump_broadcast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_abort_group();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_receive_unicast_check_bssid();
        });
        filter.modify_policy(PROMISCUOUS, |w| {
            w.set_receive_broadcast_check_bssid()
                .set_receive_unicast_check_da();
        });
    }
}

#[cfg(test)]
mod tests;
