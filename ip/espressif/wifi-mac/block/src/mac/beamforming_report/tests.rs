//! The three profiles of a beamforming report.

use oer_portable_values_bounded::bits::U32;

use super::MacBeamformingReportRate;
use crate::mac::tests::same;
use crate::registers::dictionaries::{BfReportDcm, BfReportErsu, BfReportSignalMode};

/// Each profile goes to the three modulations from the highest, then its
/// octet to the four rates of an extended-range answer.
#[test]
fn a_profile_goes_to_every_modulation_and_to_the_answers() {
    for (rate, index, mode, dcm, extended_range, answer) in [
        (
            MacBeamformingReportRate::LowestIndex,
            U32::constant::<0>(),
            BfReportSignalMode::Mode1,
            BfReportDcm::Disabled,
            BfReportErsu::Disabled,
            0x80,
        ),
        (
            MacBeamformingReportRate::DcmExtendedRange,
            U32::constant::<0>(),
            BfReportSignalMode::Mode2,
            BfReportDcm::Enabled,
            BfReportErsu::Enabled,
            0xa0,
        ),
        (
            MacBeamformingReportRate::Ofdm6M,
            U32::constant::<0xb>(),
            BfReportSignalMode::RateCode,
            BfReportDcm::Disabled,
            BfReportErsu::Disabled,
            0x80,
        ),
    ] {
        same(
            |mac| mac.set_beamforming_report_rate(rate),
            |mac| {
                let report = &mut mac.he_init_prefix;
                report.modify_bf_report_rate(|w| {
                    w.set_qam16_rate(index)
                        .set_qam16_signal_mode(mode.into())
                        .set_qam16_dcm(dcm)
                        .set_qam16_ersu(extended_range);
                });
                report.modify_bf_report_rate(|w| {
                    w.set_qpsk_rate(index)
                        .set_qpsk_signal_mode(mode.into())
                        .set_qpsk_dcm(dcm)
                        .set_qpsk_ersu(extended_range);
                });
                report.modify_bf_report_rate(|w| {
                    w.set_bpsk_rate(index)
                        .set_bpsk_signal_mode(mode.into())
                        .set_bpsk_dcm(dcm)
                        .set_bpsk_ersu(extended_range);
                });
                let answers = &mut mac.he_init_suffix;
                answers.modify_ersu_ack_rate(|w| {
                    w.set_rate_0(answer);
                });
                answers.modify_ersu_ack_rate(|w| {
                    w.set_rate_1(answer);
                });
                answers.modify_ersu_ack_rate(|w| {
                    w.set_rate_2(answer);
                });
                answers.modify_ersu_ack_rate(|w| {
                    w.set_rate_3(answer);
                });
            },
        );
    }
}
