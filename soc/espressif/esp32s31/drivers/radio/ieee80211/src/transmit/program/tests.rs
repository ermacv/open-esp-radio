//! The program of each publication, against its parts written out: the
//! rates are minted by the contract's model port, as a port mints them.

extern crate std;

use oer_ip_espressif_wifi_mac_block::TX_POWER_ENTRY_COUNT;
use oer_portable_values_bounded::Length;
use oer_portable_values_bounded::bits::{U8, U16};
use oer_protocols_ieee80211_contracts_lower_mac::RadioPort;
use oer_protocols_ieee80211_testing_model::{ModelCaps, with_port};
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::phy::{
    Dcm, HeMcs, HtGuardInterval, HtMcs, PhyRate, SpatialStreams,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::TxMic;
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacAifsn, MacBackoff, MacKeyEntryIndex, MacTxKey, MacTxPtiCount, MacTxTimeout,
};
use oer_soc_espressif_esp32s31_hal::types::{MacInterface, MacPti};

use super::*;

type Port<'id> = oer_protocols_ieee80211_testing_model::ModelPort<
    'id,
    oer_protocols_ieee80211_testing_model::StationModel,
    { oer_protocols_ieee80211_testing_model::MODEL_PLACES },
    (),
>;

/// `run` over the port that checks the rates.
fn port<R>(run: impl for<'id> FnOnce(&Port<'id>) -> R) -> R {
    let asked = core::pin::pin!(with_port(run));
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    match core::future::Future::poll(asked, &mut cx) {
        core::task::Poll::Ready(Some(answer)) => answer,
        _ => panic!("the model's port answers at once"),
    }
}

fn he(mcs: u8, gi_ltf: HeGiLtf, fec: Fec, dcm: Dcm) -> HeRate {
    HeRate::new(
        HeMcs::new(mcs).unwrap(),
        SpatialStreams::new(1).unwrap(),
        PpduBandwidth::Mhz20,
        gi_ltf,
        fec,
        dcm,
    )
    .unwrap()
}

fn ht_rate(mcs: u8, width: PpduBandwidth, guard: HtGuardInterval) -> HtRate {
    HtRate::new(HtMcs::new(mcs).unwrap(), width, guard).unwrap()
}

const SETTINGS: MacTxQueueSettings = MacTxQueueSettings {
    timeout: MacTxTimeout::time_units(U16::<9>::constant::<9>()),
    scheduler_priority: MacPti::from_bits(U32::constant::<1>()),
    packet_priority: MacPti::from_bits(U32::constant::<1>()),
    priority_count: MacTxPtiCount::from_bits(U32::constant::<1>()),
    aifsn: MacAifsn::slots(U8::<4>::constant::<3>()),
    backoff: MacBackoff::slots(U16::<10>::constant::<11>()),
    interface: MacInterface::Station,
    key: MacTxKey::entry(MacKeyEntryIndex::ZERO),
};

/// The count of an aggregate of three frames.
const THREE: MacTxDescriptorCount =
    MacTxDescriptorCount::of_head_and::<63>(Length::constant::<2>());

/// Powers no two of which are one: a rate's primary is its entry's number,
/// its alternate that and fifty.
fn powers() -> TxPowerTable {
    let mut at = 0_i8;
    TxPowerTable::new([(); TX_POWER_ENTRY_COUNT].map(|()| {
        let pair = TxPowerPair {
            primary: at,
            alternate: at + 50,
        };
        at += 1;
        pair
    }))
}

/// The control exchange `protection` at `rate`, whose power is the table's
/// entry `at`.
fn exchange(protection: MacTxProtection, rate: MacLegacyRate, at: i8) -> MacTxControlFrame {
    MacTxControlFrame {
        protection,
        rate,
        power_primary: MacTxPowerCode::of_index(at),
        power_alternate: MacTxPowerCode::of_index(at + 50),
    }
}

/// The program of a protected single of 24 octets, 36 with its MIC and FCS,
/// at `rate` in a BSS of color 37.
fn single_at(rate: PhyRate, protection: Protection, response: TxResponse) -> MacTxProgram {
    port(|port| {
        let ppdu = SinglePpdu {
            rate: port.rate(rate).unwrap().in_bss(BssColor::new(37).unwrap()),
            protection,
            response,
        };
        let psdu = TxPsdu::<64>::of(Length::constant::<24>(), TxMic::Ccmp128);
        single::<ModelCaps, 64>(&ppdu, psdu, SETTINGS, &powers())
    })
}

/// The program of an aggregate of three frames and 1 000 octets at `rate`,
/// its recipient's spacing 8 us.
fn aggregate_at(rate: PhyRate, protection: Protection) -> MacTxProgram {
    port(|port| {
        let rate = port.ampdu_rate(port.rate(rate).unwrap()).unwrap();
        let ppdu = AggregatePpdu {
            rate: rate.in_bss(BssColor::new(37).unwrap()),
            minimum: rate.minimum_subframe(MinimumMpduStartSpacing::Us8),
            protection,
        };
        let ampdu = Ampdu {
            octets: 1_000,
            count: THREE,
        };
        aggregate(&ppdu, ampdu, SETTINGS, &powers())
    })
}

/// An HE single is an S-MPDU: its length its PSDU, a delimiter's four octets
/// and the padding, 36 and 4, its color its BSS's.
#[test]
fn an_he_single_is_an_s_mpdu_in_its_links_color() {
    let rate = he(4, HeGiLtf::Ltf2xGi800Ns, Fec::Ldpc, Dcm::NotUsed);
    assert_eq!(
        single_at(PhyRate::He(rate), Protection::None, TxResponse::Ack),
        MacTxProgram::He(MacHeTxProgram::new(MacHeTxParameters {
            control: exchange(MacTxProtection::None, MacLegacyRate::Ofdm24M, 9),
            rate: MacHeRate {
                mcs: MacHeMcs::Mcs4,
                guard_interval_and_ltf: MacHeGiLtf::TwoLtf800ns,
                fec_coding: FecCoding::Ldpc,
                dcm: MacHeDcm::Off,
            },
            format: MacHeTxFormat::Smpdu,
            apep_length: MacHeApepLength::of_ampdu(40),
            bss_color: MacHeBssColor::from_bits(U32::constant::<37>()),
            spatial_reuse: MacHeSpatialReuse::code(U32::ZERO),
            software_he_control: None,
            data_power_primary: MacTxPowerCode::of_index(20),
            data_power_alternate: MacTxPowerCode::of_index(70),
            minimum_mpdu_length: MacMinimumMpduLength::octets(U32::ZERO),
            queue: SETTINGS,
        }))
    );
}

/// Its minimum is the one the plane counted its length with, at its rate.
#[test]
fn an_he_aggregate_holds_its_count_its_octets_and_its_minimum() {
    let rate = he(1, HeGiLtf::Ltf4xGi3200Ns, Fec::Bcc, Dcm::Used);
    let MacTxProgram::He(program) = aggregate_at(
        PhyRate::He(rate),
        Protection::RtsCts {
            rate: LegacyRate::Ofdm12M,
        },
    ) else {
        panic!("an HE PPDU")
    };
    let expected = |minimum| {
        MacHeTxProgram::new(MacHeTxParameters {
            control: exchange(MacTxProtection::RtsCts, MacLegacyRate::Ofdm12M, 10),
            rate: MacHeRate {
                mcs: MacHeMcs::Mcs1,
                guard_interval_and_ltf: MacHeGiLtf::FourLtf3200ns,
                fec_coding: FecCoding::Bcc,
                dcm: MacHeDcm::On,
            },
            format: MacHeTxFormat::Ampdu(THREE),
            apep_length: MacHeApepLength::of_ampdu(1_000),
            bss_color: MacHeBssColor::from_bits(U32::constant::<37>()),
            spatial_reuse: MacHeSpatialReuse::code(U32::ZERO),
            software_he_control: None,
            data_power_primary: MacTxPowerCode::of_index(17),
            data_power_alternate: MacTxPowerCode::of_index(67),
            minimum_mpdu_length: minimum,
            queue: SETTINGS,
        })
    };
    let minimum = port(|port| {
        let rate = port.ampdu_rate(port.rate(PhyRate::He(rate)).unwrap());
        rate.unwrap()
            .minimum_subframe(MinimumMpduStartSpacing::Us8)
            .octets()
    });
    assert!(minimum > 0, "the spacing has octets at every rate");
    assert_eq!(
        program,
        expected(MacMinimumMpduLength::octets(U32::new(minimum).unwrap()))
    );
}

/// HT20 MCS 7 with the short guard interval sends 260 bits a symbol of
/// 3.6 us: 73 octets in 8 us, rounded up.
#[test]
fn an_ht_aggregate_holds_its_count_its_octets_and_its_minimum() {
    let rate = ht_rate(7, PpduBandwidth::Mhz20, HtGuardInterval::Short);
    let protection = Protection::CtsToSelf {
        rate: LegacyRate::Ofdm6M,
    };
    assert_eq!(
        aggregate_at(PhyRate::Ht(rate), protection),
        MacTxProgram::Ht(MacHtTxProgram::new(MacHtTxParameters {
            control: exchange(MacTxProtection::CtsToSelf, MacLegacyRate::Ofdm6M, 11),
            rate: MacHtRate {
                mcs: MacHtMcs::Mcs7,
                guard_interval: GuardInterval::Short,
                channel_width: HtChannelWidth::Mhz20,
            },
            format: MacHtTxFormat::Ampdu(THREE),
            length: MacHtLength::of_ampdu(1_000),
            // MCS 7's entry with either guard interval.
            data_power_primary: MacTxPowerCode::of_index(23),
            data_power_alternate: MacTxPowerCode::of_index(73),
            minimum_mpdu_length: MacMinimumMpduLength::octets(U32::constant::<73>()),
            txop: MacTxop::None,
            queue: SETTINGS,
        }))
    );
}

/// A non-HT single and an HT one: the format's length, and the response a
/// non-HT PPDU's words name.
#[test]
fn a_non_ht_and_an_ht_single_hold_their_psdu_and_response() {
    let psdu = TxPsdu::<64>::of(Length::constant::<24>(), TxMic::Ccmp128);
    for (response, expected) in [
        (TxResponse::None, MacLegacyTxResponse::None),
        (TxResponse::Ack, MacLegacyTxResponse::Ack),
        (TxResponse::BlockAck, MacLegacyTxResponse::BlockAck),
    ] {
        assert_eq!(
            single_at(
                PhyRate::Legacy(LegacyRate::Cck11M(DsssPreamble::Short)),
                Protection::None,
                response
            ),
            MacTxProgram::Legacy(MacLegacyTxProgram::new(MacLegacyTxParameters {
                control: exchange(
                    MacTxProtection::None,
                    MacLegacyRate::Dsss2M(MacDsssPreamble::Short),
                    5
                ),
                rate: MacLegacyRate::Cck11M(MacDsssPreamble::Short),
                length: MacLegacyLength::of_psdu(psdu),
                data_power: MacTxPowerCode::of_index(7),
                response: expected,
                queue: SETTINGS,
            }))
        );
    }
    let rate = ht_rate(0, PpduBandwidth::Mhz20, HtGuardInterval::Normal);
    assert_eq!(
        single_at(PhyRate::Ht(rate), Protection::None, TxResponse::Ack),
        MacTxProgram::Ht(MacHtTxProgram::new(MacHtTxParameters {
            control: exchange(MacTxProtection::None, MacLegacyRate::Ofdm6M, 11),
            rate: MacHtRate {
                mcs: MacHtMcs::Mcs0,
                guard_interval: GuardInterval::Normal,
                channel_width: HtChannelWidth::Mhz20,
            },
            format: MacHtTxFormat::SingleMpdu,
            length: MacHtLength::of_psdu(psdu),
            data_power_primary: MacTxPowerCode::of_index(16),
            data_power_alternate: MacTxPowerCode::of_index(66),
            minimum_mpdu_length: MacMinimumMpduLength::octets(U32::ZERO),
            txop: MacTxop::None,
            queue: SETTINGS,
        }))
    );
}

/// The entry names a container of its own for an HE single alone.
#[test]
fn an_he_single_alone_goes_in_the_s_mpdu_container() {
    port(|port| {
        let container = |rate| {
            let rate = port.rate(rate).unwrap().in_bss(BssColor::ZERO);
            super::container(rate.phy())
        };
        let he = he(0, HeGiLtf::Ltf1xGi800Ns, Fec::Bcc, Dcm::NotUsed);
        let ht = ht_rate(0, PpduBandwidth::Mhz20, HtGuardInterval::Normal);
        assert_eq!(container(PhyRate::He(he)), TxContainer::HeSingleMpdu);
        assert_eq!(container(PhyRate::Ht(ht)), TxContainer::Mpdu);
        assert_eq!(
            container(PhyRate::Legacy(LegacyRate::Ofdm6M)),
            TxContainer::Mpdu
        );
    });
}

/// Every rate a port of the chip's limits mints goes in the MAC's words as
/// itself: no two rates have one program.
#[test]
fn every_rate_has_a_program_of_its_own() {
    let mut rates = std::vec![];
    for mcs in 0..=7 {
        for width in [PpduBandwidth::Mhz20, PpduBandwidth::Mhz40] {
            for guard in [HtGuardInterval::Normal, HtGuardInterval::Short] {
                rates.push(PhyRate::Ht(ht_rate(mcs, width, guard)));
            }
        }
    }
    for mcs in 0..=9 {
        for gi_ltf in [
            HeGiLtf::Ltf1xGi800Ns,
            HeGiLtf::Ltf2xGi800Ns,
            HeGiLtf::Ltf2xGi1600Ns,
            HeGiLtf::Ltf4xGi3200Ns,
        ] {
            for fec in [Fec::Bcc, Fec::Ldpc] {
                rates.push(PhyRate::He(he(mcs, gi_ltf, fec, Dcm::NotUsed)));
            }
        }
    }
    let programs: std::vec::Vec<_> = rates
        .iter()
        .map(|rate| single_at(*rate, Protection::None, TxResponse::Ack))
        .collect();
    for (at, program) in programs.iter().enumerate() {
        assert_eq!(programs.iter().position(|other| other == program), Some(at));
    }
}
