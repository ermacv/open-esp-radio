//! The HE initialization's prefix: every edge, one after another.

use oer_portable_values_bounded::bits::U32;

use crate::mac::tests::same;
use crate::registers::{bf_report_rate, dictionaries, he_default_control};

#[test]
fn the_prefix_makes_its_twenty_two_edges() {
    same(
        |mac| mac.init_he_prefix(),
        |mac| {
            let options = &mut mac.he_init_suffix;
            options.modify_he_default_control(|w| {
                w.set_ul_mu_disable(he_default_control::UlMuDisable::Enabled);
            });
            options.modify_he_default_control(|w| {
                w.set_ul_mu_data_disable(he_default_control::UlMuDataDisable::Enabled);
            });
            let init = &mut mac.he_init_prefix;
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
            mac.rx_bssid_list.modify_rx_bssid_list_control(|w| {
                w.set_rx_control_9_bssid_position(U32::constant::<2>());
            });
            let init = &mut mac.he_init_prefix;
            init.modify_rx_field_control(|w| {
                w.set_timeout_seconds(U32::constant::<0x3c>());
            });
            mac.second_interrupt_enable.modify_interrupt_1_enable(|w| {
                w.set_bss_color_collision_enable();
            });
            let init = &mut mac.he_init_prefix;
            init.modify_tb_tx_control(|w| {
                w.clear_clear_15();
            });
            init.modify_tb_tx_control(|w| {
                w.clear_clear_14();
            });
        },
    );
}
