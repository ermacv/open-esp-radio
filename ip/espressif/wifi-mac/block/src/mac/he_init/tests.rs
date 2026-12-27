//! The HE initialization's prefix: every edge, one after another.

use oer_portable_values_bounded::bits::U32;

use crate::mac::tests::same;
use crate::registers::{bf_report_rate, dictionaries, he_default_control};

#[test]
fn the_prefix_makes_its_twenty_two_edges() {
    same(
        |mac| mac.init_he_prefix(),
        |mac| {
            mac.words.modify_he_default_control(|w| {
                w.set_ul_mu_disable(he_default_control::UlMuDisable::Enabled);
            });
            mac.words.modify_he_default_control(|w| {
                w.set_ul_mu_data_disable(he_default_control::UlMuDataDisable::Enabled);
            });
            mac.words.modify_bf_timing_control(|w| {
                w.clear_non_tb_beam_ru_select();
            });
            mac.words.modify_bf_timing_control(|w| {
                w.clear_bit_23_opaque();
            });
            mac.words.modify_bf_timing_control(|w| {
                w.set_he_beam_hw_sequence_enable();
            });
            mac.words.modify_bf_timing_control(|w| {
                w.set_he_beam_ndp_time(0x71);
            });
            mac.words.modify_bf_timing_control(|w| {
                w.set_rx_bfrp_timeout_ms(U32::constant::<0x10>());
            });
            mac.words.modify_bf_timing_control(|w| {
                w.set_he_beam_hw_sequence_select(U32::constant::<5>());
            });
            mac.words.modify_bf_timing_control(|w| {
                w.set_bit_25_opaque();
            });
            mac.words.modify_bf_enable(|w| {
                w.set_bit_31_opaque();
            });
            mac.words.modify_bf_vector_control(|w| {
                w.set_bits_12_23_opaque(U32::constant::<0x801>());
            });
            mac.words.modify_bf_high_image(|w| {
                w.set_bits_20_31_opaque(U32::constant::<0x690>());
            });
            mac.words.modify_bf_mode_control(|w| {
                w.clear_high_selector_class();
            });
            mac.words.modify_bf_mode_control(|w| {
                w.set_high_selector_parity();
            });
            mac.words.modify_bf_report_rate(|w| {
                w.set_qam16_rate(bf_report_rate::Qam16Rate::NormalizedRate0.into())
                    .set_qam16_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                    .set_qam16_dcm(dictionaries::BfReportDcm::Disabled)
                    .set_qam16_ersu(dictionaries::BfReportErsu::Disabled);
            });
            mac.words.modify_bf_report_rate(|w| {
                w.set_qpsk_rate(bf_report_rate::QpskRate::NormalizedRate0.into())
                    .set_qpsk_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                    .set_qpsk_dcm(dictionaries::BfReportDcm::Disabled)
                    .set_qpsk_ersu(dictionaries::BfReportErsu::Disabled);
            });
            mac.words.modify_bf_report_rate(|w| {
                w.set_bpsk_rate(bf_report_rate::BpskRate::NormalizedRate0.into())
                    .set_bpsk_signal_mode(dictionaries::BfReportSignalMode::Mode1.into())
                    .set_bpsk_dcm(dictionaries::BfReportDcm::Disabled)
                    .set_bpsk_ersu(dictionaries::BfReportErsu::Disabled);
            });
            mac.words.modify_rx_bssid_list_control(|w| {
                w.set_rx_control_9_bssid_position(U32::constant::<2>());
            });
            mac.words.modify_rx_field_control(|w| {
                w.set_timeout_seconds(U32::constant::<0x3c>());
            });
            mac.words.modify_tb_tx_control(|w| {
                w.clear_clear_15();
            });
            mac.words.modify_tb_tx_control(|w| {
                w.clear_clear_14();
            });
        },
    );
}
