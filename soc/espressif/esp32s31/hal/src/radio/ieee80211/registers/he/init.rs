//! The bounded prefix of complete `hal_he_init`, through `hal_init_tb_tx`.

use oer_portable_values_bounded::bits::U32;

use crate::radio::ieee80211::registers::{MacPlacement, WifiRadioRegisters};

impl<M: MacPlacement> WifiRadioRegisters<M> {
    /// Apply the complete prefix through `hal_init_tb_tx`.
    ///
    /// SOURCE: complete `libpp.a[hal_mac_ctl.o]` parent and leaves recorded
    /// as `BLOB_LIBPP_HAL_HE_INIT_PREFIX` (an older libpp), with the pinned
    /// library's differences `BLOB_LIBPP_HAL_HE_INIT_PIN_20261108`. The transaction is
    /// twenty-two fresh-read RMW edges. The leaf's final read of the shared
    /// PHY's AGC word is not the Wi-Fi owner's: the radio system's MAC reset
    /// performs it (`RadioDomain::reset_wifi_mac_block`).
    /// It stops immediately before the parent calls `hal_init_tx_pwr`.
    pub fn initialize_mac_he_prefix(&mut self) {
        let options = &mut self.mac.wifi_mac_he_init_suffix;
        // SOURCE: BLOB_LIBPP_HAL_HE_INIT_PIN_20261108, `hal_he_init`
        // +0x0e..0x18 clears bit 31, then +0x1a..0x24 clears bit 30 alone.
        // The older oracle (BLOB_LIBPP_HAL_HE_INIT_PREFIX) cleared bits 31:30
        // in the second edge.
        options.modify_he_default_control(|w| {
            w.set_ul_mu_disable(crate::types::MacHeUplinkMultiUserDisable::Enabled);
        });
        options.modify_he_default_control(|w| {
            w.set_ul_mu_data_disable(crate::types::MacHeUplinkMultiUserDataDisable::Enabled);
        });

        let init = &mut self.mac.wifi_mac_he_init_prefix;
        init.modify_bf_timing_control(|w| {
            w.clear_non_tb_beam_ru_select();
        });
        init.modify_bf_timing_control(|w| {
            w.clear_bit_23_opaque();
        });
        init.modify_bf_timing_control(|w| {
            w.set_he_beam_hw_sequence_enable();
        });
        init.modify_bf_timing_control(|w| {
            w.set_he_beam_ndp_time(0x71);
        });
        // SOURCE: BLOB_LIBPP_HAL_HE_INIT_PIN_20261108, `hal_init_bf`
        // +0x46..0x56 replaces bits 7:1 with 0x10 and keeps bit 0. The older
        // oracle (BLOB_LIBPP_HAL_HE_INIT_PREFIX) replaced the whole low byte.
        init.modify_bf_timing_control(|w| {
            w.set_rx_bfrp_timeout_ms(U32::constant::<0x10>());
        });
        init.modify_bf_timing_control(|w| {
            w.set_he_beam_hw_sequence_select(U32::constant::<5>());
        });
        init.modify_bf_timing_control(|w| {
            w.set_bit_25_opaque();
        });

        init.modify_bf_enable(|w| {
            w.set_bit_31_opaque();
        });
        init.modify_bf_vector_control(|w| {
            w.set_bits_12_23_opaque(U32::constant::<0x801>());
        });
        init.modify_bf_high_image(|w| {
            w.set_bits_20_31_opaque(U32::constant::<0x690>());
        });
        init.modify_bf_mode_control(|w| {
            w.clear_high_selector_class();
        });
        init.modify_bf_mode_control(|w| {
            w.set_high_selector_parity();
        });

        // Complete hal_he_set_bf_report_rate(1, 0x10, 0, 0) derives signal
        // mode one, normalized rate zero, DCM false and ER-SU false, then
        // publishes the 16-QAM, QPSK and BPSK profiles in that order.
        init.modify_bf_report_rate(|w| {
            w.set_qam16_rate(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::Qam16Rate::NormalizedRate0.into(),
            )
            .set_qam16_signal_mode(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::Qam16SignalMode::Mode1.into(),
            )
            .set_qam16_dcm(crate::types::MacHeBeamformingReportDcm::Disabled)
            .set_qam16_ersu(crate::types::MacHeBeamformingReportErsu::Disabled);
        });
        init.modify_bf_report_rate(|w| {
            w.set_qpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::QpskRate::NormalizedRate0
                    .into(),
            )
            .set_qpsk_signal_mode(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::QpskSignalMode::Mode1
                    .into(),
            )
            .set_qpsk_dcm(crate::types::MacHeBeamformingReportDcm::Disabled)
            .set_qpsk_ersu(crate::types::MacHeBeamformingReportErsu::Disabled);
        });
        init.modify_bf_report_rate(|w| {
            w.set_bpsk_rate(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::BpskRate::NormalizedRate0
                    .into(),
            )
            .set_bpsk_signal_mode(
                oer_ip_espressif_wifi_mac_block::registers::bf_report_rate::BpskSignalMode::Mode1
                    .into(),
            )
            .set_bpsk_dcm(crate::types::MacHeBeamformingReportDcm::Disabled)
            .set_bpsk_ersu(crate::types::MacHeBeamformingReportErsu::Disabled);
        });

        // The complete leaf reads the shared PHY's AGC word here and discards
        // it; that read belongs to the radio system's MAC reset.

        self.mac
            .wifi_mac_rx_bssid_list
            .modify_rx_bssid_list_control(|w| {
                w.set_rx_control_9_bssid_position(U32::constant::<2>());
            });
        let init = &mut self.mac.wifi_mac_he_init_prefix;
        init.modify_rx_field_control(|w| {
            w.set_timeout_seconds(U32::constant::<0x3c>());
        });
        self.mac
            .wifi_mac_second_interrupt_enable
            .modify_interrupt_1_enable(|w| {
                w.set_bss_color_collision_enable();
            });
        let init = &mut self.mac.wifi_mac_he_init_prefix;
        init.modify_tb_tx_control(|w| {
            w.clear_clear_15();
        });
        init.modify_tb_tx_control(|w| {
            w.clear_clear_14();
        });
    }
}

#[cfg(test)]
mod tests;
