//! The sender's capabilities and its queue's program: the PPDU of a single's
//! and of an aggregate's plan, at the plan's rate with the calibrated power
//! of the MAC's table.
use super::transmit::{AggregatePlan, SinglePlan};
use oer_chips_esp32s31_hal::types::{
    GuardInterval, HtChannelWidth, MacDsssPreamble, MacHtLength, MacHtMcs, MacHtRate,
    MacHtTxFormat, MacHtTxParameters, MacHtTxProgram, MacLegacyLength, MacLegacyRate,
    MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse, MacMinimumMpduLength,
    MacTxControlFrame, MacTxPowerCode, MacTxPowerTable, MacTxProgram, MacTxProtection,
    MacTxQueueSettings, MacTxop,
};
use oer_chips_esp32s31_radio_ieee80211_port::transmit::{
    Programmed, ProgrammedAggregate, QueueProgram, Solicits, TxAmpdu, TxFrame,
};
use oer_hil_services_radio_pair::Rate;
use oer_protocols_ieee80211_contracts_port::{
    Band, FormatWidths, HardwareService, Ieee80211Capabilities, LowerMacCapabilities, PhyFormat,
    PhyRate, RateSupport, ReceiveRule, Support, TxResponse, Width,
};
use oer_protocols_ieee80211_wire::phy::{
    DsssPreamble, HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};

/// The capabilities the probe's rates, contention and lifetime are checked
/// against: the chip's queue count and backoff field; non-HT and HT rates of
/// one stream.
pub(super) struct Caps;

impl Ieee80211Capabilities for Caps {
    type SppScope = oer_protocols_ieee80211_wire::security::spp::Association;
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            he_max_mcs: None,
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Unsupported,
            spatial_streams: 1,
        },
        services: HardwareService::Fcs.set(),
        tx_queues: 4,
        max_mpdu_length: 2304,
        tx_power_ceiling_min_dbm: Some(oer_protocols_ieee80211_wire::power::Dbm::new(0)),
        individual_no_ack: PhyFormat::NonHt.set(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: 64,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: 15,
        edca_max_cw_exponent: 10,
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The probe's program. No control exchange precedes a PPDU.
pub(super) struct Program;

impl<'id> QueueProgram<SinglePlan<'id>, AggregatePlan<'id>> for Program {
    fn single<const BYTES: usize>(
        &self,
        plan: &SinglePlan<'id>,
        frame: TxFrame<BYTES>,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> Programmed {
        let (program, rate) = match form(plan.rate.get()) {
            Form::Legacy(rate, on_air) => (
                MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
                    control: control(MacLegacyRate::Ofdm6M),
                    rate,
                    length: MacLegacyLength::of_psdu(frame.psdu),
                    data_power: MacTxPowerCode::of_index(powers.at(rate.code()).primary),
                    response: match plan.response {
                        TxResponse::None => MacLegacyTxResponse::None,
                        TxResponse::Ack => MacLegacyTxResponse::Ack,
                        TxResponse::BlockAck => MacLegacyTxResponse::BlockAck,
                    },
                    queue: settings,
                })),
                PhyRate::Legacy(on_air),
            ),
            Form::Ht(rate, on_air) => (
                ht(
                    rate,
                    MacHtTxFormat::SingleMpdu,
                    MacHtLength::of_psdu(frame.psdu),
                    MacMinimumMpduLength::octets(oer_portable_bounded::bits::U32::ZERO),
                    settings,
                    powers,
                ),
                PhyRate::Ht(on_air),
            ),
        };
        Programmed {
            program,
            rate,
            solicits: match plan.response {
                TxResponse::None => Solicits::Nothing,
                TxResponse::Ack => Solicits::Ack,
                TxResponse::BlockAck => Solicits::BlockAck,
            },
        }
    }

    fn minimum(&self, plan: &AggregatePlan<'id>) -> MacMinimumMpduLength {
        MacMinimumMpduLength::octets(plan.minimum.field::<{ MacMinimumMpduLength::WIDTH }>())
    }

    fn aggregate(
        &self,
        plan: &AggregatePlan<'id>,
        ampdu: TxAmpdu,
        settings: MacTxQueueSettings,
        powers: &MacTxPowerTable,
    ) -> ProgrammedAggregate {
        let (rate, on_air) = match form(plan.rate.rate().get()) {
            Form::Ht(rate, on_air) => (rate, on_air),
            // Of the rates [`Caps`] names only the HT ones carry an A-MPDU,
            // which the rate's type does not say: another goes at the least
            // of them, and its end says so.
            Form::Legacy(..) => (LEAST.0, LEAST.1),
        };
        ProgrammedAggregate {
            program: ht(
                rate,
                MacHtTxFormat::Ampdu(ampdu.count),
                ampdu.length,
                ampdu.minimum,
                settings,
                powers,
            ),
            rate: PhyRate::Ht(on_air),
        }
    }
}

/// A PPDU's format with its rate in the MAC's words and in the air's.
enum Form {
    Legacy(MacLegacyRate, LegacyRate),
    Ht(MacHtRate, HtRate),
}

/// The least HT rate: MCS 0 at 20 MHz.
const LEAST: (MacHtRate, HtRate) = (
    MacHtRate {
        mcs: MacHtMcs::Mcs0,
        guard_interval: GuardInterval::Normal,
        channel_width: HtChannelWidth::Mhz20,
    },
    match HtRate::new(
        match HtMcs::new(0) {
            Some(mcs) => mcs,
            None => panic!("MCS 0 is an HT MCS"),
        },
        PpduBandwidth::Mhz20,
        HtGuardInterval::Normal,
    ) {
        Some(rate) => rate,
        None => panic!("20 MHz is an HT width"),
    },
);

/// The format `rate` goes in. [`Caps`] names no HE rate, so the port mints
/// none; the rate's type does not say so, and one would go at 6 Mb/s, its
/// end told at that rate.
fn form(rate: PhyRate) -> Form {
    match rate {
        PhyRate::Legacy(rate) => Form::Legacy(legacy(rate), rate),
        PhyRate::Ht(rate) => Form::Ht(
            MacHtRate {
                mcs: match rate.mcs().index() {
                    0 => MacHtMcs::Mcs0,
                    1 => MacHtMcs::Mcs1,
                    2 => MacHtMcs::Mcs2,
                    3 => MacHtMcs::Mcs3,
                    4 => MacHtMcs::Mcs4,
                    5 => MacHtMcs::Mcs5,
                    6 => MacHtMcs::Mcs6,
                    // The MCS past 7 are of more streams than the port has.
                    _ => MacHtMcs::Mcs7,
                },
                guard_interval: if rate.short_gi() {
                    GuardInterval::Short
                } else {
                    GuardInterval::Normal
                },
                channel_width: match rate.bandwidth() {
                    PpduBandwidth::Mhz40 => HtChannelWidth::Mhz40,
                    // An HT rate is of 20 or 40 MHz.
                    PpduBandwidth::Mhz20 | PpduBandwidth::Mhz80 | PpduBandwidth::Mhz160 => {
                        HtChannelWidth::Mhz20
                    }
                },
            },
            rate,
        ),
        PhyRate::He(_) => Form::Legacy(MacLegacyRate::Ofdm6M, LegacyRate::Ofdm6M),
    }
}

/// An HT PPDU's program.
fn ht(
    rate: MacHtRate,
    format: MacHtTxFormat,
    length: MacHtLength,
    minimum_mpdu_length: MacMinimumMpduLength,
    queue: MacTxQueueSettings,
    powers: &MacTxPowerTable,
) -> MacTxProgram {
    let power = powers.at(rate.code());
    MacTxProgram::Ht(MacHtTxProgram::new(MacHtTxParameters {
        control: control(control_rate(rate.mcs)),
        rate,
        format,
        length,
        data_power_primary: MacTxPowerCode::of_index(power.primary),
        data_power_alternate: MacTxPowerCode::of_index(power.alternate),
        minimum_mpdu_length,
        txop: MacTxop::None,
        queue,
    }))
}

/// No control exchange; `rate` is what the queue's words hold of one.
const fn control(rate: MacLegacyRate) -> MacTxControlFrame {
    MacTxControlFrame {
        protection: MacTxProtection::None,
        rate,
        power_primary: MacTxPowerCode::new(0),
        power_alternate: MacTxPowerCode::new(0),
    }
}

/// The control frame's rate the vendor gives an HT rate, either guard
/// interval's.
///
/// SOURCE: complete `libpp[hal_mac_tx.o]::mac_tx_get_rts_rate`: 6 Mb/s for
/// MCS 0, 12 Mb/s for MCS 1 and 2, 24 Mb/s for MCS 3 to 7.
const fn control_rate(mcs: MacHtMcs) -> MacLegacyRate {
    match mcs {
        MacHtMcs::Mcs0 => MacLegacyRate::Ofdm6M,
        MacHtMcs::Mcs1 | MacHtMcs::Mcs2 => MacLegacyRate::Ofdm12M,
        MacHtMcs::Mcs3 | MacHtMcs::Mcs4 | MacHtMcs::Mcs5 | MacHtMcs::Mcs6 | MacHtMcs::Mcs7 => {
            MacLegacyRate::Ofdm24M
        }
    }
}

/// The MAC's rate of the air's.
const fn legacy(rate: LegacyRate) -> MacLegacyRate {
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

/// The MAC's preamble of the air's.
const fn dsss(preamble: DsssPreamble) -> MacDsssPreamble {
    match preamble {
        DsssPreamble::Long => MacDsssPreamble::Long,
        DsssPreamble::Short => MacDsssPreamble::Short,
    }
}

/// The air's rate of the service's rate.
pub(super) const fn air(rate: Rate) -> LegacyRate {
    match rate {
        Rate::Ofdm6M => LegacyRate::Ofdm6M,
        Rate::Ofdm9M => LegacyRate::Ofdm9M,
        Rate::Ofdm12M => LegacyRate::Ofdm12M,
        Rate::Ofdm18M => LegacyRate::Ofdm18M,
        Rate::Ofdm24M => LegacyRate::Ofdm24M,
        Rate::Ofdm36M => LegacyRate::Ofdm36M,
        Rate::Ofdm48M => LegacyRate::Ofdm48M,
        Rate::Ofdm54M => LegacyRate::Ofdm54M,
    }
}
