//! The program of a PPDU: what the queue's words hold of the publication
//! the contract gives, in each of the chip's three formats.
//!
//! The publication names the rate by its format, the control exchange
//! ahead of the PPDU, the response it solicits and an HE PPDU's color. The
//! device gives the octets and the frames it linked, the queue's settings
//! and the calibrated powers. What no publication decides is a constant
//! here, with its `SOURCE:`.
//!
//! Every rate the port's capabilities name has its program: that they name
//! none past the chip's is checked as the image is built ([`HtRates`],
//! [`HeRates`]).

use core::marker::PhantomData;
use oer_ip_espressif_wifi_mac_block::registers::dictionaries::{
    FecCoding, GuardInterval, HtChannelWidth,
};
use oer_ip_espressif_wifi_mac_block::{
    MacDsssPreamble, MacHeApepLength, MacHeBssColor, MacHeControl, MacHeDcm, MacHeMcs, MacHeRate,
    MacHeSpatialReuse, MacHeTxFormat, MacHeTxParameters, MacHeTxProgram, MacHtLength, MacHtMcs,
    MacHtRate, MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacLegacyLength, MacLegacyRate,
    MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse, MacMinimumMpduLength,
    MacTxControlFrame, MacTxDescriptorCount, MacTxProgram, MacTxProtection, MacTxQueueSettings,
    TxPsdu,
};

use oer_ip_espressif_wifi_mac_block::registers::{he_su_signal_a1::GiLtf, pti::Txop};
use oer_ip_espressif_wifi_mac_block::transmit::TxContainer;
use oer_ip_espressif_wifi_mac_block::{TxPowerPair, TxPowerTable};
use oer_portable_values_bounded::bits::U32;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AggregatePpdu, AmpduPhy, HeSu, Ieee80211Capabilities, Protection, Single, SinglePhy,
    SinglePpdu, Width,
};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::he::BssColor;
use oer_protocols_ieee80211_wire::phy::{
    DsssPreamble, FecCoding as Fec, HeGiLtf, HeRate, HtRate, LegacyRate, PpduBandwidth,
};

/// What a PPDU is to the queue's words, as its publication and its linked frames give it: plain values
/// of the MAC's, that outlive the call which chose them. The rest is of the start ([`Self::program`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Vector {
    Legacy {
        rate: MacLegacyRate,
        length: MacLegacyLength,
        response: MacLegacyTxResponse,
    },
    Ht {
        rate: MacHtRate,
        format: MacHtTxFormat,
        length: MacHtLength,
        minimum: MacMinimumMpduLength,
    },
    He {
        rate: MacHeRate,
        color: BssColor,
        format: MacHeTxFormat,
        length: MacHeApepLength,
        minimum: MacMinimumMpduLength,
    },
}

impl Vector {
    /// The PPDU's program behind `protection`, with the queue's `settings`.
    pub(super) fn program(
        self,
        protection: Protection,
        settings: MacTxQueueSettings,
        powers: &TxPowerTable,
    ) -> MacTxProgram {
        match self {
            Self::Legacy {
                rate,
                length,
                response,
            } => MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
                control: control(protection, legacy_control(rate), powers),
                rate,
                length,
                data_power: powers.at(rate.power_entry()).primary,
                response,
                queue: settings,
            })),
            Self::Ht {
                rate,
                format,
                length,
                minimum,
            } => ht(rate, format, length, minimum, protection, settings, powers),
            Self::He {
                rate,
                color,
                format,
                length,
                minimum,
            } => he(
                (rate, color),
                format,
                length,
                minimum,
                protection,
                settings,
                powers,
            ),
        }
    }
}

/// The single `ppdu` whose frame is `psdu`.
pub(super) fn single<K: Ieee80211Capabilities, const BYTES: usize>(
    ppdu: SinglePpdu<'_, K>,
    psdu: TxPsdu<BYTES>,
) -> Vector {
    let legacy = |rate, response| Vector::Legacy {
        rate: legacy(rate),
        length: MacLegacyLength::of_psdu(psdu),
        response,
    };
    // An HT or an HE PPDU of one frame awaits its ACK: whether one may go awaiting nothing is not known
    // (`PLCP_FORMAT` of the block's facts).
    let rate = match ppdu {
        Single::Unanswered(rate) => return legacy(rate.get(), MacLegacyTxResponse::None),
        Single::BlockAckReq(rate) => return legacy(rate.get(), MacLegacyTxResponse::BlockAck),
        Single::Acked(rate) => rate,
    };
    match rate.phy() {
        SinglePhy::Legacy(rate) => legacy(rate, MacLegacyTxResponse::Ack),
        SinglePhy::Ht(rate) => Vector::Ht {
            rate: HtRates::<K>::mac(rate),
            format: MacHtTxFormat::SingleMpdu,
            length: MacHtLength::of_psdu(psdu),
            minimum: NO_NEXT,
        },
        SinglePhy::He(HeSu { rate, color }) => Vector::He {
            // MEASURE (tasks/772, 25): frames of these lengths go at HE-MCS 0.
            rate: if matches!(psdu.octets(), 242..=265) {
                MacHeRate {
                    mcs: MacHeMcs::Mcs0,
                    ..HeRates::<K>::mac(rate)
                }
            } else {
                HeRates::<K>::mac(rate)
            },
            color,
            format: MacHeTxFormat::Smpdu,
            length: MacHeApepLength::of_smpdu(psdu),
            minimum: NO_NEXT,
        },
    }
}

/// The least octets to the next frame's start in a PPDU of one frame, which
/// has no next: none.
const NO_NEXT: MacMinimumMpduLength = MacMinimumMpduLength::octets(U32::ZERO);

/// The container a single of `ppdu`'s format is sent in, which its frame's
/// entry names: an HE single is an S-MPDU.
pub(super) fn container<K>(ppdu: SinglePpdu<'_, K>) -> TxContainer {
    match ppdu {
        Single::Acked(rate) if matches!(rate.phy(), SinglePhy::He(_)) => TxContainer::HeSingleMpdu,
        Single::Unanswered(_) | Single::BlockAckReq(_) | Single::Acked(_) => TxContainer::Mpdu,
    }
}

/// What an aggregate is to its program, counted as its frames were linked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Ampdu {
    /// The A-MPDU, with its delimiters and padding.
    pub(super) octets: PsduOctets,
    /// Its frames.
    pub(super) count: MacTxDescriptorCount,
}

/// The least octets between two subframes' starts of `ppdu`, as the MAC's
/// fields and the count of its frames' delimiters hold them: one number, by
/// which both go.
pub(super) fn minimum<K: Ieee80211Capabilities>(
    ppdu: &AggregatePpdu<'_, K>,
) -> MacMinimumMpduLength {
    MacMinimumMpduLength::octets(ppdu.minimum.field::<{ MacMinimumMpduLength::WIDTH }>())
}

/// An aggregate before its frames are counted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Burst {
    Ht(MacHtRate, MacMinimumMpduLength),
    He(MacHeRate, BssColor, MacMinimumMpduLength),
}

/// The aggregate `ppdu`, none of its frames linked.
pub(super) fn burst<K: Ieee80211Capabilities>(ppdu: &AggregatePpdu<'_, K>) -> Burst {
    match ppdu.rate.phy() {
        AmpduPhy::Ht(rate) => Burst::Ht(HtRates::<K>::mac(rate), minimum(ppdu)),
        AmpduPhy::He(HeSu { rate, color }) => {
            Burst::He(HeRates::<K>::mac(rate), color, minimum(ppdu))
        }
    }
}

impl Burst {
    /// The aggregate linked as `ampdu`.
    pub(super) fn of(self, Ampdu { octets, count }: Ampdu) -> Vector {
        match self {
            Self::Ht(rate, minimum) => Vector::Ht {
                rate,
                format: MacHtTxFormat::Ampdu(count),
                length: MacHtLength::of_ampdu(octets.get()),
                minimum,
            },
            Self::He(rate, color, minimum) => Vector::He {
                rate,
                color,
                format: MacHeTxFormat::Ampdu(count),
                length: MacHeApepLength::of_ampdu(octets.get()),
                minimum,
            },
        }
    }
}

/// An HT PPDU's program.
fn ht(
    rate: MacHtRate,
    format: MacHtTxFormat,
    length: MacHtLength,
    minimum_mpdu_length: MacMinimumMpduLength,
    protection: Protection,
    queue: MacTxQueueSettings,
    powers: &TxPowerTable,
) -> MacTxProgram {
    let TxPowerPair { primary, alternate } = powers.at(rate.power_entry());
    MacTxProgram::Ht(MacHtTxProgram::new(MacHtTxParameters {
        control: control(protection, ht_control(rate.mcs), powers),
        rate,
        format,
        length,
        data_power_primary: primary,
        data_power_alternate: alternate,
        minimum_mpdu_length,
        txop: Txop::None,
        queue,
    }))
}

/// The spatial reuse of an HE PPDU's HE-SIG-A: none, the code 0.
///
/// SOURCE: `HIL_VENDOR_HE20_MCS0_DCM_RAW_2026_07_29`, whose HE-SIG-A1
/// `0xfc204087` holds 0 in bits 18:15.
const SPATIAL_REUSE: MacHeSpatialReuse = MacHeSpatialReuse::code(U32::ZERO);

/// The HE Control the queue's words give to be inserted: none. The MAC
/// inserts its own only into a frame whose entry asks for one, and no
/// entry of this port does.
///
/// SOURCE: `HIL_OPEN_HE_CONTROL_METADATA_2026_07_30`.
const HE_CONTROL: Option<MacHeControl> = None;

/// An HE SU PPDU's program.
fn he(
    (rate, color): (MacHeRate, BssColor),
    format: MacHeTxFormat,
    apep_length: MacHeApepLength,
    minimum_mpdu_length: MacMinimumMpduLength,
    protection: Protection,
    queue: MacTxQueueSettings,
    powers: &TxPowerTable,
) -> MacTxProgram {
    let TxPowerPair { primary, alternate } = powers.at(rate.power_entry());
    MacTxProgram::He(MacHeTxProgram::new(MacHeTxParameters {
        control: control(protection, he_control(rate.mcs), powers),
        rate,
        format,
        apep_length,
        bss_color: MacHeBssColor::from_bits(U32::field::<0>(u32::from(color.get()))),
        spatial_reuse: SPATIAL_REUSE,
        software_he_control: HE_CONTROL,
        data_power_primary: primary,
        data_power_alternate: alternate,
        minimum_mpdu_length,
        queue,
    }))
}

/// The control exchange of `protection`, at its rate and the power
/// calibrated for it. Without one the queue's words hold the rate `of_data`
/// the vendor gives the data's.
fn control(
    protection: Protection,
    of_data: MacLegacyRate,
    powers: &TxPowerTable,
) -> MacTxControlFrame {
    let (protection, rate) = match protection {
        Protection::None => (MacTxProtection::None, of_data),
        Protection::RtsCts { rate } => (MacTxProtection::RtsCts, legacy(rate)),
        Protection::CtsToSelf { rate } => (MacTxProtection::CtsToSelf, legacy(rate)),
    };
    let TxPowerPair { primary, alternate } = powers.at(rate.power_entry());
    MacTxControlFrame {
        protection,
        rate,
        power_primary: primary,
        power_alternate: alternate,
    }
}

/// The control frame's rate the vendor gives a non-HT rate.
///
/// SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_get_rts_rate` (size
/// `0x96`), whose answer `mac_tx_set_len` writes for every PPDU; the two
/// below are its as well.
const fn legacy_control(rate: MacLegacyRate) -> MacLegacyRate {
    match rate {
        MacLegacyRate::Dsss1M => MacLegacyRate::Dsss1M,
        MacLegacyRate::Dsss2M(preamble)
        | MacLegacyRate::Cck5M5(preamble)
        | MacLegacyRate::Cck11M(preamble) => MacLegacyRate::Dsss2M(preamble),
        MacLegacyRate::Ofdm6M | MacLegacyRate::Ofdm9M => MacLegacyRate::Ofdm6M,
        MacLegacyRate::Ofdm12M | MacLegacyRate::Ofdm18M => MacLegacyRate::Ofdm12M,
        MacLegacyRate::Ofdm24M
        | MacLegacyRate::Ofdm36M
        | MacLegacyRate::Ofdm48M
        | MacLegacyRate::Ofdm54M => MacLegacyRate::Ofdm24M,
    }
}

/// The control frame's rate the vendor gives an HT rate, either guard
/// interval's ([`legacy_control`]'s `SOURCE:`).
const fn ht_control(mcs: MacHtMcs) -> MacLegacyRate {
    match mcs {
        MacHtMcs::Mcs0 => MacLegacyRate::Ofdm6M,
        MacHtMcs::Mcs1 | MacHtMcs::Mcs2 => MacLegacyRate::Ofdm12M,
        MacHtMcs::Mcs3 | MacHtMcs::Mcs4 | MacHtMcs::Mcs5 | MacHtMcs::Mcs6 | MacHtMcs::Mcs7 => {
            MacLegacyRate::Ofdm24M
        }
    }
}

/// The control frame's rate the vendor gives an HE rate
/// ([`legacy_control`]'s `SOURCE:`).
const fn he_control(mcs: MacHeMcs) -> MacLegacyRate {
    match mcs {
        MacHeMcs::Mcs0 => MacLegacyRate::Ofdm6M,
        MacHeMcs::Mcs1 | MacHeMcs::Mcs2 => MacLegacyRate::Ofdm12M,
        MacHeMcs::Mcs3
        | MacHeMcs::Mcs4
        | MacHeMcs::Mcs5
        | MacHeMcs::Mcs6
        | MacHeMcs::Mcs7
        | MacHeMcs::Mcs8
        | MacHeMcs::Mcs9 => MacLegacyRate::Ofdm24M,
    }
}

/// The MAC's rate of the air's.
pub(crate) const fn legacy(rate: LegacyRate) -> MacLegacyRate {
    match rate {
        LegacyRate::Dsss1M => MacLegacyRate::Dsss1M,
        LegacyRate::Dsss2M(preamble) => MacLegacyRate::Dsss2M(dsss(preamble)),
        LegacyRate::Cck5M5(preamble) => MacLegacyRate::Cck5M5(dsss(preamble)),
        LegacyRate::Cck11M(preamble) => MacLegacyRate::Cck11M(dsss(preamble)),
        LegacyRate::Ofdm6M => MacLegacyRate::Ofdm6M,
        LegacyRate::Ofdm9M => MacLegacyRate::Ofdm9M,
        LegacyRate::Ofdm12M => MacLegacyRate::Ofdm12M,
        LegacyRate::Ofdm18M => MacLegacyRate::Ofdm18M,
        LegacyRate::Ofdm24M => MacLegacyRate::Ofdm24M,
        LegacyRate::Ofdm36M => MacLegacyRate::Ofdm36M,
        LegacyRate::Ofdm48M => MacLegacyRate::Ofdm48M,
        LegacyRate::Ofdm54M => MacLegacyRate::Ofdm54M,
    }
}

/// The air's rate of the MAC's: [`legacy`]'s inverse.
pub(crate) const fn of_legacy(rate: MacLegacyRate) -> LegacyRate {
    match rate {
        MacLegacyRate::Dsss1M => LegacyRate::Dsss1M,
        MacLegacyRate::Dsss2M(preamble) => LegacyRate::Dsss2M(of_dsss(preamble)),
        MacLegacyRate::Cck5M5(preamble) => LegacyRate::Cck5M5(of_dsss(preamble)),
        MacLegacyRate::Cck11M(preamble) => LegacyRate::Cck11M(of_dsss(preamble)),
        MacLegacyRate::Ofdm6M => LegacyRate::Ofdm6M,
        MacLegacyRate::Ofdm9M => LegacyRate::Ofdm9M,
        MacLegacyRate::Ofdm12M => LegacyRate::Ofdm12M,
        MacLegacyRate::Ofdm18M => LegacyRate::Ofdm18M,
        MacLegacyRate::Ofdm24M => LegacyRate::Ofdm24M,
        MacLegacyRate::Ofdm36M => LegacyRate::Ofdm36M,
        MacLegacyRate::Ofdm48M => LegacyRate::Ofdm48M,
        MacLegacyRate::Ofdm54M => LegacyRate::Ofdm54M,
    }
}

const fn of_dsss(preamble: MacDsssPreamble) -> DsssPreamble {
    match preamble {
        MacDsssPreamble::Long => DsssPreamble::Long,
        MacDsssPreamble::Short => DsssPreamble::Short,
    }
}

/// The MAC's preamble of the air's.
const fn dsss(preamble: DsssPreamble) -> MacDsssPreamble {
    match preamble {
        DsssPreamble::Long => MacDsssPreamble::Long,
        DsssPreamble::Short => MacDsssPreamble::Short,
    }
}

/// The HT rates of the capabilities `K`, each of which the MAC sends.
struct HtRates<K>(PhantomData<K>);

impl<K: Ieee80211Capabilities> HtRates<K> {
    /// The MAC sends HT MCS 0 to 7.
    const SENT: () = {
        if let Some(most) = K::CAPS.rates.ht_max_mcs
            && most.index() > 7
        {
            panic!("the capabilities name an HT MCS past the MAC's 7");
        }
    };

    /// `rate` in the MAC's words.
    const fn mac(rate: HtRate) -> MacHtRate {
        const { Self::SENT };
        MacHtRate {
            mcs: match rate.mcs().index() {
                0 => MacHtMcs::Mcs0,
                1 => MacHtMcs::Mcs1,
                2 => MacHtMcs::Mcs2,
                3 => MacHtMcs::Mcs3,
                4 => MacHtMcs::Mcs4,
                5 => MacHtMcs::Mcs5,
                6 => MacHtMcs::Mcs6,
                // 7, the capabilities' last.
                _ => MacHtMcs::Mcs7,
            },
            guard_interval: if rate.short_gi() {
                GuardInterval::Short
            } else {
                GuardInterval::Normal
            },
            // The MAC sends a chain at the width it is given, whatever the second channel holds.
            //
            // SOURCE(esp32s31): HW_WIFIMAC_SECOND_CHANNEL_NOT_SENSED_20261224.
            channel_width: match rate.bandwidth() {
                PpduBandwidth::Mhz40 => HtChannelWidth::Mhz40,
                // An HT rate is of 20 or 40 MHz.
                PpduBandwidth::Mhz20 | PpduBandwidth::Mhz80 | PpduBandwidth::Mhz160 => {
                    HtChannelWidth::Mhz20
                }
            },
        }
    }
}

/// The HE SU rates of the capabilities `K`, each of which the MAC sends.
struct HeRates<K>(PhantomData<K>);

impl<K: Ieee80211Capabilities> HeRates<K> {
    /// The MAC sends HE MCS 0 to 9 on one stream at 20 MHz: its signal
    /// fields hold the one width and one stream ([`MacHeRate`]).
    const SENT: () = {
        let caps = K::CAPS;
        if let Some(most) = caps.rates.he_max_mcs {
            if most.index() > 9 {
                panic!("the capabilities name an HE MCS past the MAC's 9");
            }
            if caps.rates.spatial_streams.count() > 1 {
                panic!("the capabilities name a second spatial stream");
            }
            if !Width::Mhz20.set().includes(caps.formats.he) {
                panic!("the capabilities name an HE width past 20 MHz");
            }
        }
    };

    /// `rate` in the MAC's words.
    const fn mac(rate: HeRate) -> MacHeRate {
        const { Self::SENT };
        MacHeRate {
            mcs: match rate.mcs().index() {
                0 => MacHeMcs::Mcs0,
                1 => MacHeMcs::Mcs1,
                2 => MacHeMcs::Mcs2,
                3 => MacHeMcs::Mcs3,
                4 => MacHeMcs::Mcs4,
                5 => MacHeMcs::Mcs5,
                6 => MacHeMcs::Mcs6,
                7 => MacHeMcs::Mcs7,
                8 => MacHeMcs::Mcs8,
                // 9, the capabilities' last.
                _ => MacHeMcs::Mcs9,
            },
            guard_interval_and_ltf: match rate.gi_ltf() {
                HeGiLtf::Ltf1xGi800Ns => GiLtf::OneLtf800ns,
                HeGiLtf::Ltf2xGi800Ns => GiLtf::TwoLtf800ns,
                HeGiLtf::Ltf2xGi1600Ns => GiLtf::TwoLtf1600ns,
                HeGiLtf::Ltf4xGi3200Ns => GiLtf::FourLtf3200ns,
            },
            fec_coding: match rate.fec() {
                Fec::Bcc => FecCoding::Bcc,
                Fec::Ldpc => FecCoding::Ldpc,
            },
            dcm: if rate.dcm() {
                MacHeDcm::On
            } else {
                MacHeDcm::Off
            },
        }
    }
}

#[cfg(test)]
mod tests;
