//! What the MAC does about a Trigger by itself, and what it says of it.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use super::Mac;
use crate::registers::{
    dictionaries::TriggerBasedTid,
    disable_bitmap,
    ersu_and_vht_control::TbCareCcaAndNav,
    hardware_bsr,
    he_default_control::{UlMuDataDisable, UlMuDisable},
    he_obss_narrow_band_ru_control::{ClassDisable, GlobalDisable},
    he_tb_diagnostics_trigger, psdu, timing, user,
};

/// A traffic identifier of the buffer status report and of an answer to a
/// Trigger.
pub type MacHeTid = Index<{ hardware_bsr::COUNT }>;

/// The MAC's counters of the Triggers it took and of its answers.
///
/// Each wraps at its width: compare two readings by a wrapping subtraction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeTbStatistics {
    /// Trigger frames accepted by the MAC.
    pub rx_trigger_count: u16,
    /// Trigger-based transmission opportunities entered by the MAC.
    pub transmission_count: u16,
    /// Trigger responses for which the MAC appended a QoS Null frame.
    pub qos_null_count: u16,
    /// MEASURE: the answers that the channel or a NAV held back.
    pub withheld: u16,
}

/// The MAC's last calculation of an answer to a Trigger: its four words, each
/// a reading of its own and not one capture. Compare two about a known
/// Trigger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MacHeTbTxDiagnostics {
    /// The answer's times.
    pub timing: timing::R,
    /// The answer's lengths.
    pub psdu: psdu::R,
    /// The Trigger's common part, and how many frames the answer held.
    pub trigger: he_tb_diagnostics_trigger::R,
    /// The Trigger's part for this station.
    pub user: user::R,
}

impl<P: Placement> Mac<P> {
    /// Apply the two UL MU disable flags of an HE Operating Mode Control.
    ///
    /// SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_he.o]`
    /// `wifi_htc_omc_txcb` and `libpp.a[hal_mac_ctl.o]::hal_he_set_ul_mu`.
    /// The callback takes `UL MU Disable` and `UL MU Data Disable` from
    /// HT-Control bits 11 and 17; the leaf publishes them to bits 31 and 30 of
    /// `0x2010_4c80` by two fresh-read RMWs. The leaf runs against this:
    /// `BLOB_LIBPP_TRIGGER_ANSWERS_RUN_20261230`.
    pub fn set_he_uplink_multi_user_disable(
        &mut self,
        uplink: UlMuDisable,
        uplink_data: UlMuDataDisable,
    ) {
        let words = &mut self.words;
        words.modify_he_default_control(|w| {
            w.set_ul_mu_disable(uplink);
        });
        words.modify_he_default_control(|w| {
            w.set_ul_mu_data_disable(uplink_data);
        });
    }

    /// Whether the buffer status report and an answer to a Trigger count one
    /// traffic identifier's frames. The MAC answers a MU-BAR for an identifier
    /// that is counted alone (`HW_WIFIMAC_TRIGGER_ANSWERS_20261224`).
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_set_tid_bitmap` and
    /// `libpp.a[hal_mac_ctl.o]::hal_he_clr_tid_bitmap`, which the BlockAck
    /// agreements' ends in `libnet80211.a[ieee80211_ht.o]` call: a read that
    /// gives the eight identifiers' bits, and an RMW of the word with them. Both run against this:
    /// `BLOB_LIBPP_TRIGGER_ANSWERS_RUN_20261230`.
    pub fn set_he_trigger_based_tid(&mut self, tid: MacHeTid, state: TriggerBasedTid) {
        let words = &mut self.words;
        // REDUNDANT: the read before the change. The vendor takes the eight
        // bits from it and the word's others from its second read (+0x8 of
        // both functions, then +0xc of the one and +0x12 of the other). Whether
        // the read has an effect of its own is not known, and so it stays.
        words.read_he_buffer_status_control();
        words.modify_he_buffer_status_control(|w| {
            match tid.get() {
                0 => w.set_trigger_based_tid_0_enabled(state),
                1 => w.set_trigger_based_tid_1_enabled(state),
                2 => w.set_trigger_based_tid_2_enabled(state),
                3 => w.set_trigger_based_tid_3_enabled(state),
                4 => w.set_trigger_based_tid_4_enabled(state),
                5 => w.set_trigger_based_tid_5_enabled(state),
                6 => w.set_trigger_based_tid_6_enabled(state),
                // The index is below eight.
                _ => w.set_trigger_based_tid_7_enabled(state),
            };
        });
    }

    /// No identifier's frames counted, as after the MAC's start.
    pub(super) fn clear_he_trigger_based_tids(&mut self) {
        let none = TriggerBasedTid::Disabled;
        self.words.modify_he_buffer_status_control(|w| {
            w.set_trigger_based_tid_0_enabled(none);
            w.set_trigger_based_tid_1_enabled(none);
            w.set_trigger_based_tid_2_enabled(none);
            w.set_trigger_based_tid_3_enabled(none);
            w.set_trigger_based_tid_4_enabled(none);
            w.set_trigger_based_tid_5_enabled(none);
            w.set_trigger_based_tid_6_enabled(none);
            w.set_trigger_based_tid_7_enabled(none);
        });
    }

    /// Whether an answer to a Trigger minds the channel's state and the NAV.
    ///
    /// Of the NAV that is what another network reserved, and not its own (IEEE Std 802.11-2024, 26.5.2.5).
    /// SOURCE(esp32s31): `HW_WIFIMAC_NAV_BY_WHOSE_RESERVATION_20261231`, and by 40 MHz
    /// `HW_WIFIMAC_NAV_BY_BOTH_WIDTHS_OF_40_MHZ_20261231`. A CF-End of one kind ends the other's too
    /// (`HW_WIFIMAC_NAV_ENDED_BY_THE_OTHER_KIND_20261231`), and the TXOP of an HE signal field reserves nothing
    /// (`HW_WIFIMAC_NO_NAV_BY_THE_TXOP_OF_HE_20261231`), with the vendor's firmware too
    /// (`HW_WIFIMAC_THE_VENDORS_HAS_NO_NAV_BY_THE_TXOP_OF_HE_20261231`).
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_debug.o]::dbg_tb_ignore_cca_enable` and its strings: a set
    /// bit is "tb care CCA and NAV", and the vendor's switch, which none of its
    /// own code calls, clears it. It runs against this: `BLOB_LIBPP_TRIGGER_ANSWERS_RUN_20261230`.
    pub fn set_he_trigger_based_cca_and_nav_care(&mut self, care: TbCareCcaAndNav) {
        self.words.modify_ersu_and_vht_control(|w| {
            w.set_tb_care_cca_and_nav(care);
        });
    }

    /// Whether an answer to a Trigger may go on a narrow resource unit while a
    /// neighbor's network does not take one. Nothing calls it, here or at the
    /// vendor's.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_disable_obss_narrow_bw_ru`, size `0x3e`:
    /// a store of the bitmap, not read before, and two fresh-read RMWs. The whole is its name's meaning; what a bit of
    /// the bitmap and of the five classes stands for is not established. It runs against this:
    /// `BLOB_LIBPP_TRIGGER_ANSWERS_RUN_20261230`.
    pub fn set_he_obss_narrow_band_ru(&mut self, state: GlobalDisable) {
        let (bitmap, classes) = match state {
            GlobalDisable::Enabled => (U32::ZERO, ClassDisable::AllEnabled),
            GlobalDisable::Disabled => (
                U32::constant::<{ disable_bitmap::VALUE_MAX }>(),
                ClassDisable::AllDisabled,
            ),
        };
        let words = &mut self.words;
        words.store_disable_bitmap(disable_bitmap::Whole {
            value: bitmap,
            bits_24_31_opaque: 0,
        });
        words.modify_he_obss_narrow_band_ru_control(|w| {
            w.set_class_disable(classes.into());
        });
        words.modify_he_obss_narrow_band_ru_control(|w| {
            w.set_global_disable(state);
        });
    }

    /// Read the counters of the Triggers and of the answers.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_mac_ctl.o]::hal_he_get_rx_trigger_cnt`,
    /// `libpp.a[hal_mac_ctl.o]::hal_he_get_tb_times_cnt` and
    /// `libpp.a[hal_mac_ctl.o]::hal_he_get_tb_qosnull_cnt`.
    pub fn he_trigger_based_statistics(&self) -> MacHeTbStatistics {
        let words = &self.words;
        let transmission = words.read_tb_transmission();
        MacHeTbStatistics {
            rx_trigger_count: words.read_rx_trigger().count(),
            transmission_count: transmission.count(),
            qos_null_count: transmission.qos_null_count(),
            withheld: words.read_tb_not_sent().tb_cca_cancel_count(),
        }
    }

    /// Read what the MAC calculated for its last answer to a Trigger.
    ///
    /// SOURCE(esp32s31): complete pinned
    /// `libpp.a[hal_debug.o]::dbg_read_axtb_diag` and its `WDEVAXTBDIAG0..3`
    /// format strings.
    pub fn he_trigger_based_tx_diagnostics(&self) -> MacHeTbTxDiagnostics {
        let words = &self.words;
        MacHeTbTxDiagnostics {
            timing: words.read_timing(),
            psdu: words.read_psdu(),
            trigger: words.read_he_tb_diagnostics_trigger(),
            user: words.read_user(),
        }
    }
}

#[cfg(test)]
mod tests;
