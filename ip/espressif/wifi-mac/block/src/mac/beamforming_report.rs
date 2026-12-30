//! The rate that the MAC answers a beamforming poll with.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::bits::U32;

use super::Mac;
use crate::registers::{
    bf_report_rate,
    dictionaries::{BfReportDcm, BfReportErsu, BfReportSignalMode, ErsuAckRate},
    plcp1,
};

/// How a compressed beamforming report goes, and an answer in the
/// extended-range format with it: one of the vendor's three profiles.
///
/// SOURCE(esp32s31): complete `libpp[trc.o]::trc_set_bf_report_rate`, size
/// `0x52`, which has no fourth; it chooses by the link's metric and by what
/// the peer takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacBeamformingReportRate {
    /// A good link: the lowest index of mode one, as the cold init sets.
    LowestIndex,
    /// A bad link to a peer that takes both: the lowest HE index with DCM in
    /// the extended-range format, and the answers' rates to match.
    DcmExtendedRange,
    /// A bad link otherwise: OFDM at 6 Mb/s.
    Ofdm6M,
}

/// One profile's four fields, as each of the three modulations takes them.
struct Profile {
    rate: U32<{ bf_report_rate::BPSK_RATE_WIDTH }>,
    mode: BfReportSignalMode,
    dcm: BfReportDcm,
    extended_range: BfReportErsu,
}

impl MacBeamformingReportRate {
    /// SOURCE(esp32s31): `libpp[hal_mac_ctl.o]::hal_he_set_bf_report_rate`
    /// takes a rate's code as it is in mode zero, and in another the offset of
    /// a code in its block of ten: the code `0x10` that both others are asked
    /// with is index zero.
    const fn profile(self) -> Profile {
        match self {
            Self::LowestIndex => Profile {
                rate: U32::ZERO,
                mode: BfReportSignalMode::Mode1,
                dcm: BfReportDcm::Disabled,
                extended_range: BfReportErsu::Disabled,
            },
            Self::DcmExtendedRange => Profile {
                rate: U32::ZERO,
                mode: BfReportSignalMode::Mode2,
                dcm: BfReportDcm::Enabled,
                extended_range: BfReportErsu::Enabled,
            },
            Self::Ofdm6M => Profile {
                rate: plcp1::Rate::Ofdm6m.bits(),
                mode: BfReportSignalMode::RateCode,
                dcm: BfReportDcm::Disabled,
                extended_range: BfReportErsu::Disabled,
            },
        }
    }

    const fn extended_range_answers(self) -> ErsuAckRate {
        match self {
            Self::LowestIndex | Self::Ofdm6M => ErsuAckRate::Ordinary,
            Self::DcmExtendedRange => ErsuAckRate::ExtendedRange,
        }
    }
}

impl<P: Placement> Mac<P> {
    /// Set the rate of the beamforming reports, and that of the answers in the
    /// extended-range format, which goes with it.
    ///
    /// It goes after [`Self::install_he_association`], which writes those
    /// answers' rates again, the ordinary ones, and before the leave, which
    /// writes the start's profile. Which of the three a link has is a policy's
    /// answer.
    ///
    /// SOURCE(esp32s31): complete `libpp[trc.o]::trc_set_bf_report_rate` with
    /// its two leaves, `libpp[hal_mac_ctl.o]::hal_he_set_bf_report_rate`
    /// (three fresh-read RMWs, 16-QAM first) and
    /// `libpp[hal_mac_ctl.o]::hal_he_set_ersu_ack_rate` (four, the low octet
    /// first).
    pub fn set_beamforming_report_rate(&mut self, rate: MacBeamformingReportRate) {
        self.set_report_rate(rate);
        self.set_extended_range_answer_rate(rate.extended_range_answers());
    }

    /// The rate of the reports alone.
    pub(super) fn set_report_rate(&mut self, rate: MacBeamformingReportRate) {
        let Profile {
            rate: index,
            mode,
            dcm,
            extended_range,
        } = rate.profile();
        let words = &mut self.words;
        words.modify_bf_report_rate(|w| {
            w.set_qam16_rate(index)
                .set_qam16_signal_mode(mode.into())
                .set_qam16_dcm(dcm)
                .set_qam16_ersu(extended_range);
        });
        words.modify_bf_report_rate(|w| {
            w.set_qpsk_rate(index)
                .set_qpsk_signal_mode(mode.into())
                .set_qpsk_dcm(dcm)
                .set_qpsk_ersu(extended_range);
        });
        words.modify_bf_report_rate(|w| {
            w.set_bpsk_rate(index)
                .set_bpsk_signal_mode(mode.into())
                .set_bpsk_dcm(dcm)
                .set_bpsk_ersu(extended_range);
        });
    }
}

#[cfg(test)]
mod tests;
