use oer_protocols_ieee80211_wire::he::{HeTxopDurationRtsThreshold, TxopRtsSaid};
use oer_protocols_ieee80211_wire::phy::{
    FecCoding, HeGiLtf, HeMcs, HeRate, HtMcs, HtRate, SpatialStreams,
};

use super::*;
use oer_protocols_ieee80211_wire::protection::ErpProtection;

/// Basic {1, 2, 5.5, 11} with all ERP-OFDM rates supported but not basic,
/// the hostapd 802.11g default.
const DSSS_BASIC: ([u8; 8], [u8; 4]) = (
    [0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24],
    [0x30, 0x48, 0x60, 0x6c],
);
/// Basic {6, 12, 24} OFDM rates only.
const OFDM_BASIC: ([u8; 8], [u8; 4]) = (
    [0x02, 0x04, 0x0b, 0x16, 0x8c, 0x12, 0x98, 0x24],
    [0xb0, 0x48, 0x60, 0x6c],
);

fn basic(rates: ([u8; 8], [u8; 4])) -> BasicRates {
    BasicRates::from_rate_elements(&rates.0, &rates.1)
}

const LONG: RtsThreshold = RtsThreshold::At(PsduOctets::new(2346));

fn policy(erp: ErpProtection, ht: HtProtectionMode, basic_rates: BasicRates) -> ProtectionPolicy {
    ProtectionPolicy::new(
        BssProtection {
            erp,
            ht,
            basic_rates,
            short_preamble: true,
            ..BssProtection::UNPROTECTED
        },
        LONG,
    )
}

/// What goes ahead of `ppdu`, where no time is asked.
fn settled(policy: &ProtectionPolicy, ppdu: ProtectedPpdu) -> Protection {
    match policy.select(ppdu) {
        Ahead::Settled(protection) => protection,
        open @ (Ahead::ByTxop { .. } | Ahead::ByLength { .. }) => panic!("{open:?} of {ppdu:?}"),
    }
}

fn ht(mcs: u8, bandwidth: PpduBandwidth) -> PhyRate {
    PhyRate::Ht(
        HtRate::new(
            HtMcs::new(mcs).unwrap(),
            bandwidth,
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal,
        )
        .unwrap(),
    )
}

fn he(mcs: u8) -> HeRate {
    HeRate::new(
        HeMcs::new(mcs).unwrap(),
        SpatialStreams::ONE,
        PpduBandwidth::Mhz20,
        HeGiLtf::Ltf2xGi800Ns,
        FecCoding::Bcc,
        oer_protocols_ieee80211_wire::phy::Dcm::NotUsed,
    )
    .unwrap()
}

fn mpdu(rate: PhyRate, receiver: TxReceiver, length: u32) -> ProtectedPpdu {
    ProtectedPpdu {
        rate,
        receiver,
        psdu: TxPsdu::Mpdu(PsduOctets::new(length)),
    }
}

fn ampdu(rate: PhyRate, receiver: TxReceiver) -> ProtectedPpdu {
    ProtectedPpdu {
        rate,
        receiver,
        psdu: TxPsdu::Ampdu,
    }
}

const OFDM24: PhyRate = PhyRate::Legacy(LegacyRate::Ofdm24M);
const CCK11_SHORT: LegacyRate = LegacyRate::Cck11M(DsssPreamble::Short);

#[test]
fn erp_protection_sends_cts_to_self_at_a_dsss_rate_for_every_receiver() {
    let policy = policy(
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
        ),
        HtProtectionMode::None,
        basic(DSSS_BASIC),
    );
    for receiver in [TxReceiver::Individual, TxReceiver::Group] {
        assert_eq!(
            settled(&policy, mpdu(OFDM24, receiver, 100)),
            Protection::CtsToSelf { rate: CCK11_SHORT }
        );
    }
    let dsss = PhyRate::Legacy(CCK11_SHORT);
    assert_eq!(
        settled(&policy, mpdu(dsss, TxReceiver::Individual, 100)),
        Protection::None
    );
}

#[test]
fn barker_preamble_mode_keeps_dsss_control_frames_long() {
    let barker = policy(
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x06]),
        ),
        HtProtectionMode::None,
        basic(DSSS_BASIC),
    );
    assert_eq!(
        settled(
            &barker,
            mpdu(PhyRate::Legacy(LegacyRate::Ofdm54M), TxReceiver::Group, 100)
        ),
        Protection::CtsToSelf {
            rate: LegacyRate::Cck11M(DsssPreamble::Long)
        }
    );
}

#[test]
fn ht_protection_uses_rts_for_individual_and_cts_to_self_for_group_receivers() {
    let policy = policy(
        ErpProtection::NONE,
        HtProtectionMode::Nonmember,
        basic(OFDM_BASIC),
    );
    let rate = ht(7, PpduBandwidth::Mhz40);
    assert_eq!(
        settled(&policy, mpdu(rate, TxReceiver::Individual, 100)),
        Protection::RtsCts {
            rate: LegacyRate::Ofdm24M
        }
    );
    assert_eq!(
        settled(&policy, mpdu(rate, TxReceiver::Group, 100)),
        Protection::CtsToSelf {
            rate: LegacyRate::Ofdm24M
        }
    );
    // Twenty-megahertz mode protects only forty-megahertz PPDUs.
    let twenty = self::policy(
        ErpProtection::NONE,
        HtProtectionMode::TwentyMhz,
        basic(OFDM_BASIC),
    );
    assert_eq!(
        settled(
            &twenty,
            mpdu(ht(7, PpduBandwidth::Mhz20), TxReceiver::Individual, 100)
        ),
        Protection::None
    );
}

#[test]
fn control_rate_is_the_fastest_basic_rate_not_faster_than_the_data_rate() {
    let policy = policy(
        ErpProtection::NONE,
        HtProtectionMode::NonHtMixed,
        basic(OFDM_BASIC),
    );
    assert_eq!(
        policy.control_rate(ht(0, PpduBandwidth::Mhz20)),
        LegacyRate::Ofdm6M
    );
    assert_eq!(
        policy.control_rate(ht(1, PpduBandwidth::Mhz20)),
        LegacyRate::Ofdm12M
    );
    assert_eq!(
        policy.control_rate(ht(3, PpduBandwidth::Mhz20)),
        LegacyRate::Ofdm24M
    );
    // Slower than every basic rate: the slowest.
    assert_eq!(
        policy.control_rate(PhyRate::Legacy(LegacyRate::Dsss2M(DsssPreamble::Long))),
        LegacyRate::Ofdm6M
    );
    // ERP without a DSSS basic rate: the ERP mandatory DSSS rates.
    let erp = self::policy(
        ErpProtection::new(
            oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(false),
        ),
        HtProtectionMode::None,
        basic(OFDM_BASIC),
    );
    assert_eq!(
        erp.control_rate(PhyRate::Legacy(LegacyRate::Ofdm9M)),
        LegacyRate::Cck5M5(DsssPreamble::Short)
    );
}

#[test]
fn every_basic_set_selects_the_required_control_rate() {
    use oer_portable_values_bounded::Member;
    use oer_protocols_ieee80211_wire::rates::SupportedRate;
    let rows = <SupportedRate as Member>::ALL;
    for mask in 0..1 << rows.len() {
        for dsss_only in [false, true] {
            let encoded: std::vec::Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, row)| row.units() | 0x80)
                .collect();
            let selected = BasicRates::from_rate_elements(&encoded, &[]);
            let eligible = |rate: &LegacyRate| !dsss_only || !rate.is_ofdm();
            let candidates = if selected.rates().any(|rate| eligible(&rate)) {
                selected
            } else {
                BasicRates::ERP_MANDATORY
            };
            let policy = policy(
                ErpProtection::new(
                    oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0])
                        .with_use_protection(dsss_only)
                        .with_barker(false),
                ),
                HtProtectionMode::None,
                selected,
            );
            for data in rows.iter().map(|row| row.rate()) {
                let expected = candidates
                    .rates()
                    .filter(eligible)
                    .map(LegacyRate::data_rate)
                    .filter(|kbps| *kbps <= data.data_rate())
                    .max()
                    .unwrap_or_else(|| {
                        candidates
                            .rates()
                            .filter(eligible)
                            .map(LegacyRate::data_rate)
                            .min()
                            .unwrap()
                    });
                let actual = policy.control_rate(PhyRate::Legacy(data));
                assert_eq!(
                    actual.data_rate(),
                    expected,
                    "set {mask:#x}, ERP {dsss_only}, data {data:?}"
                );
                assert!(!dsss_only || !actual.is_ofdm());
            }
        }
    }
}

#[test]
fn the_length_threshold_protects_a_long_psdu_to_one_receiver() {
    let policy = policy(
        ErpProtection::NONE,
        HtProtectionMode::None,
        basic(OFDM_BASIC),
    );
    let rate = PhyRate::Legacy(LegacyRate::Ofdm54M);
    let of = |ppdu| settled(&policy, ppdu);
    let rts = Protection::RtsCts {
        rate: LegacyRate::Ofdm24M,
    };
    assert_eq!(
        of(mpdu(rate, TxReceiver::Individual, 2346)),
        Protection::None
    );
    assert_eq!(of(mpdu(rate, TxReceiver::Individual, 2347)), rts);
    assert_eq!(of(mpdu(rate, TxReceiver::Group, 4000)), Protection::None);
    // How long an aggregate is, is known as its last frame joined; how wide it may be, before.
    let aggregate = |policy: &ProtectionPolicy| {
        policy.select(ampdu(ht(7, PpduBandwidth::Mhz40), TxReceiver::Individual))
    };
    let ahead = aggregate(&policy);
    let of_length =
        |octets| ahead.protection(PsduOctets::new(octets), |_, _| panic!("no time is asked"));
    assert_eq!(of_length(2346), Protection::None);
    assert_eq!(of_length(2347), rts);
    assert_eq!((ahead.longest(), ahead.behind()), (rts, Widest::Channel));
    let cck = self::policy(
        ErpProtection::NONE,
        HtProtectionMode::None,
        basic(DSSS_BASIC),
    );
    assert_eq!(aggregate(&cck).behind(), Widest::Mhz20);
    let off = ProtectionPolicy::new(policy.bss, RtsThreshold::Off);
    assert_eq!(
        settled(&off, mpdu(rate, TxReceiver::Individual, 4000)),
        Protection::None
    );
}

/// `bss` with the network's threshold of `units`.
fn with_threshold(bss: BssProtection, units: u16) -> ProtectionPolicy {
    let said = TxopRtsSaid::from_field(oer_portable_values_bounded::bits::U16::new(units).unwrap());
    let he_txop_rts_threshold = TxopRtsThreshold::Off.after(said);
    let bss = BssProtection {
        he_txop_rts_threshold,
        ..bss
    };
    ProtectionPolicy::new(bss, LONG)
}

/// The network's threshold asks the time of what goes to one device, at any rate, and stands in the
/// place of the length's (IEEE Std 802.11-2024, 10.3.5 and 26.2.1).
#[test]
fn a_txop_as_long_as_the_networks_threshold_begins_with_an_rts() {
    let bss = policy(
        ErpProtection::NONE,
        HtProtectionMode::None,
        basic(OFDM_BASIC),
    )
    .bss;
    let policy = with_threshold(bss, 64);
    let one = TxReceiver::Individual;
    let dsss = PhyRate::Legacy(LegacyRate::Dsss1M);
    for (ppdu, rate) in [
        (ampdu(PhyRate::He(he(7)), one), LegacyRate::Ofdm24M),
        (mpdu(PhyRate::He(he(7)), one, 4000), LegacyRate::Ofdm24M),
        (mpdu(dsss, one, 100), LegacyRate::Ofdm6M),
    ] {
        let ahead = policy.select(ppdu);
        let mut asked = None;
        let shorter = ahead.protection(PsduOctets::ZERO, |threshold, _| {
            asked = Some(threshold);
            Txop::Shorter
        });
        assert_eq!(asked, Some(Duration::from_micros(2_048)));
        assert_eq!(shorter, Protection::None);
        let rts = Protection::RtsCts { rate };
        assert_eq!(
            ahead.protection(PsduOctets::ZERO, |_, _| Txop::Reaches),
            rts
        );
        assert_eq!(ahead.longest(), rts);
    }
    assert_eq!(
        settled(&policy, mpdu(PhyRate::He(he(7)), TxReceiver::Group, 4000)),
        Protection::None,
        "a group answers no RTS"
    );
    // What the other rules ask of a shorter one stays, and an RTS that they ask waits for no time.
    let erp = with_threshold(
        BssProtection {
            erp: ErpProtection::new(
                oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
            ),
            ..bss
        },
        64,
    );
    let ahead = erp.select(ampdu(PhyRate::He(he(7)), one));
    assert!(matches!(
        ahead.protection(PsduOctets::ZERO, |_, _| Txop::Shorter),
        Protection::CtsToSelf { .. }
    ));
    let mixed = with_threshold(
        BssProtection {
            ht: HtProtectionMode::NonHtMixed,
            ..bss
        },
        64,
    );
    assert!(matches!(
        settled(&mixed, ampdu(PhyRate::He(he(7)), one)),
        Protection::RtsCts { .. }
    ));
}

/// Of the threshold's codes 0 and 1023 name no time: with either the length's threshold stands.
#[test]
fn a_threshold_that_names_no_time_leaves_the_rule_of_the_length() {
    let bss = policy(
        ErpProtection::NONE,
        HtProtectionMode::None,
        basic(OFDM_BASIC),
    )
    .bss;
    let rate = PhyRate::He(he(0));
    for units in [0, 1023] {
        let policy = with_threshold(bss, units);
        let of = |ppdu| settled(&policy, ppdu);
        assert!(matches!(
            policy.select(ampdu(rate, TxReceiver::Individual)),
            Ahead::ByLength { .. }
        ));
        assert_eq!(
            of(mpdu(rate, TxReceiver::Individual, 2346)),
            Protection::None
        );
        assert!(matches!(
            of(mpdu(rate, TxReceiver::Individual, 2347)),
            Protection::RtsCts { .. }
        ));
    }
}

/// Behind a DSSS or CCK frame nothing is wider than 20 MHz, an RTS and a CTS-to-self alike; behind
/// an OFDM one, and behind none, a PPDU is as wide as the channel.
#[test]
fn nothing_wider_than_20_mhz_goes_behind_a_dsss_or_cck_frame() {
    let wide = ht(7, PpduBandwidth::Mhz40);
    let erp = ErpProtection::new(
        oer_protocols_ieee80211_wire::protection::ErpInformation::from_bytes([0x03]),
    );
    let one = TxReceiver::Individual;
    for (erp, mode, rates, widest) in [
        (
            ErpProtection::NONE,
            HtProtectionMode::TwentyMhz,
            DSSS_BASIC,
            Widest::Mhz20,
        ),
        (
            ErpProtection::NONE,
            HtProtectionMode::TwentyMhz,
            OFDM_BASIC,
            Widest::Channel,
        ),
        (erp, HtProtectionMode::None, OFDM_BASIC, Widest::Mhz20),
        (
            ErpProtection::NONE,
            HtProtectionMode::None,
            DSSS_BASIC,
            Widest::Channel,
        ),
    ] {
        let policy = policy(erp, mode, basic(rates));
        let policy = ProtectionPolicy::new(policy.bss, RtsThreshold::Off);
        assert_eq!(policy.select(ampdu(wide, one)).behind(), widest);
    }
}

#[test]
fn the_erp_mandatory_rates_are_the_seven_every_erp_station_supports() {
    // SOURCE: IEEE Std 802.11-2024, 18.1.2 (Introduction): what an ERP station must send and receive.
    let kbps: std::vec::Vec<u32> = BasicRates::ERP_MANDATORY
        .rates()
        .map(|rate| rate.data_rate().kbps())
        .collect();
    assert_eq!(kbps, [1000, 2000, 5500, 11_000, 6000, 12_000, 24_000]);
}

/// The answer's rate is the highest basic one of the PPDU's class up to its non-HT reference rate,
/// and the highest mandatory one where the network has none so slow (IEEE Std 802.11-2024,
/// 10.6.6.5.2 and Table 10-10).
#[test]
fn a_ppdu_is_answered_at_a_basic_rate_up_to_its_reference() {
    use LegacyRate::{Dsss1M, Ofdm6M, Ofdm12M, Ofdm24M};
    let he = |mcs| PhyRate::He(he(mcs));
    let own = [0x82, 0x84, 0x8b, 0x96, 0x8c, 0x12, 0x18, 0x24];
    let six_alone = (own, [0x30, 0x48, 0x60, 0x6c]);
    for (rates, rate, answered) in [
        (OFDM_BASIC, he(0), Ofdm6M),
        (OFDM_BASIC, he(1), Ofdm12M),
        // Its reference is 18 Mb/s, though it sends 25.8.
        (OFDM_BASIC, he(2), Ofdm12M),
        (OFDM_BASIC, he(3), Ofdm24M),
        (OFDM_BASIC, he(9), Ofdm24M),
        (OFDM_BASIC, ht(7, PpduBandwidth::Mhz40), Ofdm24M),
        (OFDM_BASIC, PhyRate::Legacy(Dsss1M), Dsss1M),
        (six_alone, he(9), Ofdm6M),
        (DSSS_BASIC, he(9), Ofdm24M),
        (DSSS_BASIC, he(0), Ofdm6M),
    ] {
        let policy = policy(ErpProtection::NONE, HtProtectionMode::None, basic(rates));
        assert_eq!(policy.answer_rate(rate), answered, "{rate:?}");
    }
}

/// 0 leaves the threshold as it was, 1023 ends it, and any other takes its place, whatever it was
/// (IEEE Std 802.11-2024, 26.2.1).
#[test]
fn an_element_changes_the_threshold_by_its_code() {
    let at = |units| TxopRtsThreshold::At(HeTxopDurationRtsThreshold::new(units).unwrap());
    let off = TxopRtsThreshold::Off;
    for (was, field, is) in [
        (off, 0, off),
        (at(64), 0, at(64)),
        (off, 1023, off),
        (at(64), 1023, off),
        (off, 1, at(1)),
        (at(64), 1022, at(1022)),
    ] {
        assert_eq!(
            was.after(TxopRtsSaid::from_field(
                oer_portable_values_bounded::bits::U16::new(field).unwrap()
            )),
            is
        );
    }
}
