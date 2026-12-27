//! The bounded prefix of complete `hal_he_init`, through `hal_init_tb_tx`.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use super::Mac;
use crate::registers::{bf_report_rate, dictionaries, he_default_control};

impl<P: Placement> Mac<P> {
    /// Apply the complete prefix through `hal_init_tb_tx`.
    ///
    /// SOURCE(esp32s31): complete `libpp.a[hal_mac_ctl.o]` parent and leaves recorded
    /// as `BLOB_LIBPP_HAL_HE_INIT_PREFIX` (an older libpp), with the pinned
    /// library's differences `BLOB_LIBPP_HAL_HE_INIT_PIN_20261108`. The transaction is
    /// twenty-one fresh-read RMW edges: the leaf's one more opens the BSS color's collision in
    /// the second interrupt bank, which nobody serves ([`Self::open_interrupts`]). The leaf's final read of the shared
    /// PHY's AGC word is not the MAC's owner's: the chip performs it at the
    /// block's reset.
    /// It stops immediately before the parent calls `hal_init_tx_pwr`.
    pub(crate) fn init_he_prefix(&mut self) {
        let options = &mut self.he_init_suffix;
        // SOURCE(esp32s31): BLOB_LIBPP_HAL_HE_INIT_PIN_20261108, `hal_he_init`
        // +0x0e..0x18 clears bit 31, then +0x1a..0x24 clears bit 30 alone.
        // The older oracle (BLOB_LIBPP_HAL_HE_INIT_PREFIX) cleared bits 31:30
        // in the second edge.
        options.modify_he_default_control(|w| {
            w.set_ul_mu_disable(he_default_control::UlMuDisable::Enabled);
        });
        options.modify_he_default_control(|w| {
            w.set_ul_mu_data_disable(he_default_control::UlMuDataDisable::Enabled);
        });

        let init = &mut self.he_init_prefix;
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
        // SOURCE(esp32s31): BLOB_LIBPP_HAL_HE_INIT_PIN_20261108, `hal_init_bf`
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
            w.set_qam16_rate(bf_report_rate::Qam16Rate::NormalizedRate0.into())
                .set_qam16_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                .set_qam16_dcm(dictionaries::BfReportDcm::Disabled)
                .set_qam16_ersu(dictionaries::BfReportErsu::Disabled);
        });
        init.modify_bf_report_rate(|w| {
            w.set_qpsk_rate(bf_report_rate::QpskRate::NormalizedRate0.into())
                .set_qpsk_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                .set_qpsk_dcm(dictionaries::BfReportDcm::Disabled)
                .set_qpsk_ersu(dictionaries::BfReportErsu::Disabled);
        });
        init.modify_bf_report_rate(|w| {
            w.set_bpsk_rate(bf_report_rate::BpskRate::NormalizedRate0.into())
                .set_bpsk_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                .set_bpsk_dcm(dictionaries::BfReportDcm::Disabled)
                .set_bpsk_ersu(dictionaries::BfReportErsu::Disabled);
        });

        // The complete leaf reads the shared PHY's AGC word here and discards
        // it; that read is the chip's, at the block's reset.

        self.rx_bssid_list.modify_rx_bssid_list_control(|w| {
            w.set_rx_control_9_bssid_position(U32::constant::<2>());
        });
        let init = &mut self.he_init_prefix;
        init.modify_rx_field_control(|w| {
            w.set_timeout_seconds(U32::constant::<0x3c>());
        });
        let init = &mut self.he_init_prefix;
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
