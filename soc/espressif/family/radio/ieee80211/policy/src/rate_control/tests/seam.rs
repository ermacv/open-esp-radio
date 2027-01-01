//! The controller through its seam: what it answers for a peer, at a width, and what
//! the ends of exchanges teach it.

extern crate std;

use std::vec::Vec;

use oer_portable_values_power::Dbm;
use oer_portable_values_power::Snr;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AckSnr, AggregateEnd, AggregateOutcome, AmpduCapabilities, Band, BlockAckReport, BlockAckSnr,
    FormatWidths, Ieee80211Capabilities, IndeterminateCause, LinkMetric, LowerMacCapabilities,
    MpduOctets, RateSupport, ReceiveRule, RetryPlan, SingleResponse, SnrSample, SoundingReport,
    Support, TxOutcome, Width,
};
use oer_protocols_ieee80211_core_upper_mac::phy_mode::{HePeer, PeerFormat};
use oer_protocols_ieee80211_core_upper_mac::rate_control::{
    AloneLeft, MpduOutcome, NegotiatedLegacyRates, RateControl, RatePeer,
};
use oer_protocols_ieee80211_wire::{
    channel::{Channel, ChannelWidth},
    ht::ht_peer_capabilities,
    phy::{
        FecCoding, HeGiLtf, HeMcs, HtGuardInterval, HtMcs, HtRate, PhyRate, PpduBandwidth,
        SpatialStreams,
    },
};

use super::{NonZeroU16, at, tally};

use super::super::{
    EspressifRateControl, RateScheduleKind, RateScheduleState, Standing, schedule_state,
};
use crate::rate_record::RateScheduleRef;
use crate::rate_schedule::{record, record_count, schedule_publication_limit};
use crate::retry_ladder::ordinary_retry_rate;

/// The S31's rates.
struct Caps;

impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: Support::Supported,
            ofdm: Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            ht_short_guard: Width::Mhz20.set().union(Width::Mhz40.set()),
            he_max_mcs: HeMcs::new(9),
            he_dcm: Support::Unsupported,
            he_ldpc: Support::Supported,
            spatial_streams: SpatialStreams::ONE,
        },
        ampdu: AmpduCapabilities::NONE,
        max_mpdu_length: MpduOctets::constant::<2304>(),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<0>(),
        rx_block_ack_max_window: None,
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// The same port without HE's LDPC and above HE-MCS 7.
struct Narrow;

impl Ieee80211Capabilities for Narrow {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        rates: RateSupport {
            he_max_mcs: HeMcs::new(7),
            he_ldpc: Support::Unsupported,
            ..Caps::CAPS.rates
        },
        ..Caps::CAPS
    };
}

/// A port without HE.
struct NoHe;

impl Ieee80211Capabilities for NoHe {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        rates: RateSupport {
            he_max_mcs: None,
            he_ldpc: Support::Unsupported,
            ..Caps::CAPS.rates
        },
        ..Caps::CAPS
    };
}

/// The same port with the short guard interval at 20 MHz alone.
struct ShortAt20;

impl Ieee80211Capabilities for ShortAt20 {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        rates: RateSupport {
            ht_short_guard: Width::Mhz20.set(),
            ..Caps::CAPS.rates
        },
        ..Caps::CAPS
    };
}

type Control = EspressifRateControl<Caps>;

/// The controller of `peer` on the port `K`.
fn control_on<K: Ieee80211Capabilities + 'static>(
    peer: &RatePeer,
    metric: LinkMetric,
) -> EspressifRateControl<K> {
    RateControl::new((), peer, &K::CAPS.rates, metric)
}

fn control(peer: &RatePeer, metric: LinkMetric) -> Control {
    control_on(peer, metric)
}

fn legacy_rates() -> NegotiatedLegacyRates {
    NegotiatedLegacyRates::from_rate_elements(&[2, 4, 11, 22, 12, 18, 24, 36], &[48, 72, 96, 108])
        .unwrap()
}

fn legacy_peer() -> RatePeer {
    RatePeer {
        format: PeerFormat::NonHt,
        legacy_rates: legacy_rates(),
    }
}

/// An HT20 peer, with or without the 20 MHz short guard
/// interval.
fn ht_peer_at_20_mhz(gi: HtGuardInterval) -> RatePeer {
    let mut element = [0_u8; 28];
    element[..6].copy_from_slice(&[
        45,
        26,
        if gi == HtGuardInterval::Short {
            0x20
        } else {
            0
        },
        0,
        0x17,
        0xff,
    ]);
    RatePeer {
        format: PeerFormat::Ht {
            width: Width::Mhz20,
            ht: ht_peer_capabilities(&element).unwrap(),
        },
        legacy_rates: legacy_rates(),
    }
}

/// An HT40 peer, with or without the 40 MHz short guard interval.
fn ht_peer_at_40_mhz(gi40: HtGuardInterval) -> RatePeer {
    let mut element = [0_u8; 28];
    // Supported Channel Width Set, SM power save disabled and the 20 MHz
    // short guard interval; the 40 MHz one on request.
    let info = if gi40 == HtGuardInterval::Short {
        0x6e
    } else {
        0x2e
    };
    element[..6].copy_from_slice(&[45, 26, info, 0, 0x17, 0xff]);
    RatePeer {
        format: PeerFormat::Ht {
            width: Width::Mhz40,
            ht: ht_peer_capabilities(&element).unwrap(),
        },
        ..ht_peer_at_20_mhz(HtGuardInterval::Short)
    }
}

fn he_link() -> RatePeer {
    he_link_of(he_peer())
}

fn he_link_of(he: HePeer) -> RatePeer {
    RatePeer {
        format: PeerFormat::He {
            ht: *ht_peer_at_20_mhz(HtGuardInterval::Short)
                .format
                .ht()
                .unwrap(),
            he,
        },
        legacy_rates: legacy_rates(),
    }
}

/// The metric of a frame `db` dB over the noise floor.
fn metric(db: i8) -> LinkMetric {
    LinkMetric::new(Dbm::new(db), Dbm::new(0))
}

/// The rate of every transmission of `plan`.
fn rates(plan: &RetryPlan<PhyRate>) -> Vec<PhyRate> {
    plan.stages()
        .flat_map(|stage| core::iter::repeat_n(stage.rate, usize::from(stage.transmissions.get())))
        .collect()
}

fn first(control: &Control) -> PhyRate {
    control.alone(Width::Mhz40).first().rate
}

/// The highest HE-MCS of what `control` would send: of a frame alone with all its
/// retries, and of an aggregate.
fn highest_he(control: &Control) -> (Option<u8>, Option<u8>) {
    let he = |rate| match rate {
        PhyRate::He(rate) => Some(rate.mcs().index()),
        _ => None,
    };
    (
        rates(&control.alone(Width::Mhz20))
            .into_iter()
            .filter_map(he)
            .max(),
        he(control.aggregate(Width::Mhz20)),
    )
}

/// A PPDU of ours with one HE-LTF is taken by nobody, so a peer that says it receives them is sent none.
#[test]
fn a_peer_that_receives_one_he_ltf_is_sent_two() {
    let peer = he_link_of(he_peer_with(0x70, [0xfd, 0xff], &HE_OPERATION));
    assert!(
        peer.format
            .he()
            .unwrap()
            .capabilities
            .supports_one_ltf_800ns_gi()
    );
    let mut short = 0;
    for db in 0..=70 {
        let control = control(&peer, metric(db));
        let sent = rates(&control.alone(Width::Mhz20))
            .into_iter()
            .chain([control.aggregate(Width::Mhz20)]);
        for rate in sent {
            if let PhyRate::He(rate) = rate {
                assert_ne!(rate.gi_ltf(), HeGiLtf::Ltf1xGi800Ns, "{db} dB: {rate:?}");
                short += u32::from(rate.gi_ltf() == HeGiLtf::Ltf2xGi800Ns);
            }
        }
    }
    assert!(short > 0);
}

#[test]
fn a_peer_of_he_mcs_0_to_7_is_sent_none_above_it() {
    let peer = he_link_of(he_peer_of([0xfc, 0xff]));
    let clean = Evidence::Measured(60);
    // The rate of frames sent alone follows the aggregates' where there are any, and
    // rises by itself where there are none.
    for aggregates in [true, false] {
        let mut control = control(&peer, metric(60));
        // Where the link begins.
        assert_eq!(highest_he(&control), (Some(7), Some(7)));
        let mut now = 1_000_000;
        // Down on a channel that loses all, and up again on a clean one, twice.
        for _ in 0..2 {
            for _ in 0..40 {
                now += 150_000;
                if aggregates {
                    control.aggregate_settled(at(now), tally(500, 0), &block_acked(clean));
                }
                lost(&mut control, at(now), 8);
            }
            let (alone, aggregate) = highest_he(&control);
            assert!(alone < Some(7), "it fell");
            assert_eq!(aggregate < Some(7), aggregates);
            for turn in 0..20_000 {
                now += 2_000;
                control.alone_left(at(now), NonZeroU16::MIN, &acked(clean));
                if aggregates && turn % 100 == 0 {
                    control.aggregate_settled(at(now), tally(500, 500), &block_acked(clean));
                }
                let (alone, aggregate) = highest_he(&control);
                assert!(alone <= Some(7) && aggregate <= Some(7));
            }
            assert_eq!(highest_he(&control), (Some(7), Some(7)), "it rose");
        }
    }
}

/// The state of what a control knows, to say that nothing of it moved.
fn state(control: &Control) -> std::string::String {
    std::format!("{:?}", control.association())
}

/// A response's evidence, as the S31's: measured, or named by its hardware condition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Evidence {
    Measured(i8),
    StatusWithoutSample,
}

impl Evidence {
    fn sample(self) -> SnrSample {
        match self {
            Self::Measured(snr) => SnrSample::Measured(Snr::new(snr)),
            Self::StatusWithoutSample => SnrSample::Unmeasured,
        }
    }
}

impl AckSnr for Evidence {
    fn snr_sample(&self) -> SnrSample {
        self.sample()
    }
}

impl BlockAckSnr for Evidence {
    fn snr_sample(&self) -> SnrSample {
        self.sample()
    }
}

fn acked(ack: Evidence) -> AloneLeft<Evidence> {
    AloneLeft::Delivered(SingleResponse::Ack(ack))
}

/// `control` hears that an MPDU was given up after `transmissions`.
fn lost(
    control: &mut impl RateControl,
    now: oer_portable_time_values::Instant,
    transmissions: u16,
) {
    let transmissions = NonZeroU16::new(transmissions).expect("it went");
    control.alone_ended(now, transmissions, MpduOutcome::Unacknowledged, None);
}

fn block_acked(ack: Evidence) -> AggregateOutcome<Evidence, ()> {
    TxOutcome::Ended(AggregateEnd::Delivered {
        report: BlockAckReport::new(
            oer_protocols_ieee80211_wire::sequence::SequenceNumber::ZERO,
            0b111,
        ),
        ack,
    })
}

/// The contract's walk of a frame sent alone, a transmission at a time: down the
/// ladder of its first rate, the last rate where the ladder has none, for as many
/// transmissions as the record grants.
fn walked(control: &Control, schedule: RateScheduleRef, width: Width) -> Vec<PhyRate> {
    let initial = control.decode.rate(schedule, width);
    let mut last = initial;
    (0..schedule_publication_limit(schedule))
        .map(|failures| {
            if failures > 0
                && let Some(rate) = ordinary_retry_rate(initial, failures)
            {
                last = control.decode.negotiated(rate);
            }
            last
        })
        .collect()
}

/// A port of both widths of HT.
struct Wide;

impl Ieee80211Capabilities for Wide {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        formats: FormatWidths {
            ht: Width::Mhz20.set().union(Width::Mhz40.set()),
            ..Caps::CAPS.formats
        },
        ..Caps::CAPS
    };
}

/// Asked with the width of the channel, the controller names no rate that the channel does not
/// carry, whatever it has learned: so the engine never comes to the slowest rate, which it sends at
/// in place of a plan that has none.
#[test]
fn asked_with_the_channels_width_it_names_only_rates_of_the_channel() {
    let dsss = RatePeer {
        legacy_rates: NegotiatedLegacyRates::from_rate_elements(&[2, 4, 11, 22], &[]).unwrap(),
        ..legacy_peer()
    };
    let (short, normal) = (HtGuardInterval::Short, HtGuardInterval::Normal);
    for peer in [
        dsss,
        legacy_peer(),
        ht_peer_at_20_mhz(short),
        ht_peer_at_20_mhz(normal),
        ht_peer_at_40_mhz(short),
        ht_peer_at_40_mhz(normal),
        he_link(),
        he_link_of(he_peer_of([0xfc, 0xff])),
    ] {
        for (width, channel) in [
            (Width::Mhz20, ChannelWidth::Mhz20),
            (Width::Mhz40, ChannelWidth::Mhz40Above),
            (Width::Mhz40, ChannelWidth::Mhz40Below),
        ] {
            let channel = Channel::ghz2_4(6, channel).unwrap();
            for signal in [5, 25, 60] {
                let mut control = control_on::<Wide>(&peer, metric(signal));
                let mut seen = Vec::new();
                let mut names = |control: &EspressifRateControl<Wide>| {
                    let mut named = rates(&control.alone(width));
                    named.push(control.aggregate(width));
                    for rate in named {
                        assert!(
                            Wide::CAPS.supports_rate(rate, channel),
                            "{rate:?} on {channel:?} of {:?}",
                            peer.format
                        );
                        if !seen.contains(&rate) {
                            seen.push(rate);
                        }
                    }
                };
                names(&control);
                let mut now = 1_000_000;
                // Down on a channel that loses all, and up again on a clean one.
                for _ in 0..40 {
                    now += 150_000;
                    control.aggregate_settled(
                        at(now),
                        tally(500, 0),
                        &block_acked(Evidence::Measured(signal)),
                    );
                    lost(&mut control, at(now), 8);
                    names(&control);
                }
                for turn in 0..4_000 {
                    now += 10_000;
                    control.alone_left(at(now), NonZeroU16::MIN, &acked(Evidence::Measured(60)));
                    if turn % 20 == 0 {
                        control.aggregate_settled(
                            at(now),
                            tally(500, 500),
                            &block_acked(Evidence::Measured(60)),
                        );
                    }
                    names(&control);
                }
                assert!(seen.len() > 3, "it went through its rates: {seen:?}");
            }
        }
    }
}

#[test]
fn a_frame_sent_alone_walks_the_vendor_s_ladder_for_its_whole_budget() {
    for (peer, kinds) in [
        (
            legacy_peer(),
            &[RateScheduleKind::Dot11B, RateScheduleKind::Dot11G][..],
        ),
        (
            ht_peer_at_40_mhz(HtGuardInterval::Short),
            &[RateScheduleKind::Dot11N][..],
        ),
        (he_link(), &[RateScheduleKind::Dot11Ax][..]),
    ] {
        let mut control = control(&peer, metric(60));
        for kind in kinds {
            for index in 0..record_count(*kind) {
                let schedule = record(*kind, u8::try_from(index).unwrap());
                // The Long Range records, which no link of ours reaches.
                if matches!(schedule_state(schedule).rate.get(), 0x29 | 0x2a) {
                    continue;
                }
                control.association.runtime.current_schedule =
                    RateScheduleState::of(schedule, Standing::Settled);
                for width in [Width::Mhz20, Width::Mhz40] {
                    assert_eq!(
                        rates(&control.alone(width)),
                        walked(&control, schedule, width),
                        "{kind:?} {index} {width:?}"
                    );
                }
            }
        }
    }
}

/// The rate as HT, which it is.
fn ht(rate: PhyRate) -> HtRate {
    match rate {
        PhyRate::Ht(rate) => rate,
        rate => panic!("an HT link's rate is {rate:?}"),
    }
}

#[test]
fn a_40_mhz_link_whose_channel_becomes_20_keeps_its_mcs() {
    let mut control = control(&ht_peer_at_40_mhz(HtGuardInterval::Short), metric(60));
    // At the rate it began with, and at each that it comes to under pressure.
    for _ in 0..24 {
        let asked = state(&control);
        let wide = rates(&control.alone(Width::Mhz40));
        let narrow = rates(&control.alone(Width::Mhz20));
        assert_eq!(wide.len(), narrow.len());
        for (wide, narrow) in wide.iter().zip(&narrow) {
            match (*wide, *narrow) {
                (PhyRate::Ht(wide), PhyRate::Ht(narrow)) => {
                    assert_eq!(wide.bandwidth(), PpduBandwidth::Mhz40);
                    assert_eq!(narrow.bandwidth(), PpduBandwidth::Mhz20);
                    assert_eq!(wide.mcs(), narrow.mcs());
                }
                (wide, narrow) => assert_eq!(wide, narrow),
            }
        }
        let (wide_one, narrow_one) = (
            ht(control.aggregate(Width::Mhz40)),
            ht(control.aggregate(Width::Mhz20)),
        );
        assert_eq!(wide_one.bandwidth(), PpduBandwidth::Mhz40);
        assert_eq!(narrow_one.bandwidth(), PpduBandwidth::Mhz20);
        assert_eq!(wide_one.mcs(), narrow_one.mcs());
        // Being asked moves nothing: the 40 MHz are back with the channel.
        assert_eq!(state(&control), asked);
        assert_eq!(rates(&control.alone(Width::Mhz40)), wide);
        lost(&mut control, at(1), 8);
        control.aggregate_settled(
            at(1),
            tally(500, 0),
            &TxOutcome::<AggregateEnd<Evidence, ()>>::Ended(AggregateEnd::AckTimeout),
        );
    }
    let slowest = first(&control);
    assert!(!matches!(slowest, PhyRate::Ht(rate) if rate.mcs().index() == 7));
}

#[test]
fn the_guard_interval_is_the_peer_s_word_for_each_width() {
    // The short one at 20 MHz alone.
    let control = control(&ht_peer_at_40_mhz(HtGuardInterval::Normal), metric(60));
    let first = |width| ht(control.alone(width).first().rate);
    assert_eq!(first(Width::Mhz40).mcs(), first(Width::Mhz20).mcs());
    assert!(!first(Width::Mhz40).short_gi());
    assert!(first(Width::Mhz20).short_gi());
}

/// A peer that receives the short guard interval at both widths gets it where the port sends it.
#[test]
fn the_guard_interval_is_the_port_s_word_too() {
    let peer = ht_peer_at_40_mhz(HtGuardInterval::Short);
    let control = control_on::<ShortAt20>(&peer, metric(60));
    let first = |width| ht(control.alone(width).first().rate);
    assert!(!first(Width::Mhz40).short_gi());
    assert!(first(Width::Mhz20).short_gi());
}

#[test]
fn a_20_mhz_link_is_no_wider_for_being_asked_at_40() {
    let control = control(&ht_peer_at_20_mhz(HtGuardInterval::Short), metric(60));
    assert_eq!(
        rates(&control.alone(Width::Mhz40)),
        rates(&control.alone(Width::Mhz20))
    );
    assert_eq!(
        control.aggregate(Width::Mhz40).bandwidth(),
        PpduBandwidth::Mhz20
    );
}

#[test]
fn every_rate_belongs_to_the_negotiated_legacy_set() {
    for (supported, extended) in [
        (&[0x82, 0x84, 0x8b, 0x96][..], &[][..]),
        (&[0x82, 0x84][..], &[][..]),
        (&[0x82, 0x8b][..], &[0x0c, 0x30][..]),
        (&[0x8c][..], &[][..]),
        (
            &[0x82, 0x84, 0x8b, 0x96][..],
            &[12, 18, 24, 36, 48, 72, 96, 108][..],
        ),
    ] {
        for mut peer in [
            legacy_peer(),
            ht_peer_at_20_mhz(HtGuardInterval::Short),
            ht_peer_at_40_mhz(HtGuardInterval::Short),
            he_link(),
        ] {
            peer.legacy_rates =
                NegotiatedLegacyRates::from_rate_elements(supported, extended).unwrap();
            for signal in [-20, 0, 20, 60, 100] {
                let mut control = control(&peer, metric(signal));
                for _ in 0..32 {
                    let mut asked = rates(&control.alone(Width::Mhz40));
                    asked.push(control.aggregate(Width::Mhz40));
                    for rate in asked {
                        if let PhyRate::Legacy(rate) = rate {
                            assert!(peer.legacy_rates.contains(rate), "{peer:?}: {rate:?}");
                        } else {
                            assert!(peer.format.ht().is_some(), "{peer:?}");
                        }
                    }
                    lost(&mut control, at(1), 32);
                }
            }
        }
    }
}

#[test]
fn an_he_rate_is_within_what_the_port_sends() {
    let he = |rate| match rate {
        PhyRate::He(rate) => (rate.mcs().index(), rate.fec()),
        rate => panic!("an HE link starts at {rate:?}"),
    };
    let whole = control(&he_link(), metric(60));
    assert_eq!(he(first(&whole)), (9, FecCoding::Ldpc));
    let narrow = control_on::<Narrow>(&he_link(), metric(60));
    assert_eq!(
        he(narrow.alone(Width::Mhz20).first().rate),
        (7, FecCoding::Bcc)
    );
    assert_eq!(he(narrow.aggregate(Width::Mhz20)), (7, FecCoding::Bcc));
    // A port without HE has a controller for the links that it does have.
    let peer = ht_peer_at_20_mhz(HtGuardInterval::Short);
    let without = control_on::<NoHe>(&peer, metric(60));
    assert_eq!(
        without.alone(Width::Mhz20).first().rate,
        first(&control(&peer, metric(60)))
    );
}

#[test]
fn a_link_s_reports_go_at_the_profile_of_its_metric() {
    let report = |peer: &RatePeer, db| control(peer, metric(db)).report();
    assert_eq!(report(&he_link(), 14), Some(SoundingReport::LowestIndex));
    assert_eq!(
        report(&he_link(), 13),
        Some(SoundingReport::DcmExtendedRange)
    );
    // Of a network whose access point disables the extended range, a peer with 6 Mb/s and one without it.
    let mut disables = HE_OPERATION;
    disables[5] = 1;
    let with = he_link_of(he_peer_by([0xfd, 0xff], &disables));
    assert_eq!(report(&with, 13), Some(SoundingReport::Ofdm6M));
    let without = RatePeer {
        legacy_rates: NegotiatedLegacyRates::from_rate_elements(&[2, 4, 11, 22, 24, 48], &[])
            .unwrap(),
        ..with
    };
    assert_eq!(report(&without, 13), Some(SoundingReport::LowestIndex));
    // Nobody sounds a link without HE.
    let without = ht_peer_at_20_mhz(HtGuardInterval::Short);
    assert_eq!(report(&without, 14), None);
}

#[test]
fn a_weaker_link_starts_at_a_slower_rate() {
    let peer = ht_peer_at_20_mhz(HtGuardInterval::Short);
    let weakest = first(&control(&peer, metric(i8::MIN)));
    let strong = first(&control(&peer, metric(60)));
    assert!(weakest.data_rate() < strong.data_rate());
}

#[test]
fn every_ht_schedule_rate_takes_the_short_guard_interval_exactly_where_the_peer_supports_it() {
    let with = control(&ht_peer_at_20_mhz(HtGuardInterval::Short), metric(60)).decode;
    let without = control(&ht_peer_at_20_mhz(HtGuardInterval::Normal), metric(60)).decode;
    let mut long_in_schedule = 0;
    for index in 0..14 {
        let schedule = crate::rate_schedule::record(RateScheduleKind::Dot11N, index);
        let raw = crate::rate_code::phy_rate(
            schedule.kind(),
            schedule_state(schedule).rate,
            PpduBandwidth::Mhz20,
        );
        if let Some(PhyRate::Ht(rate)) = raw {
            let (PhyRate::Ht(short), PhyRate::Ht(long)) = (
                with.rate(schedule, Width::Mhz20),
                without.rate(schedule, Width::Mhz20),
            ) else {
                panic!("an HT schedule decodes to HT");
            };
            assert!(short.short_gi());
            assert!(!long.short_gi());
            assert_eq!(short.mcs(), rate.mcs());
            assert_eq!(long.mcs(), rate.mcs());
            long_in_schedule += usize::from(!rate.short_gi());
        }
    }
    // The schedule itself names long-GI rates, MCS 7 among them.
    assert!(long_in_schedule > 0);
}

#[test]
fn an_association_at_the_long_guard_mcs7_record_sends_with_the_short_guard_interval() {
    let decode = control(&ht_peer_at_40_mhz(HtGuardInterval::Short), metric(60)).decode;
    let schedule = crate::rate_schedule::record(RateScheduleKind::Dot11N, 1);
    assert_eq!(
        decode.rate(schedule, Width::Mhz40).data_rate().kbps(),
        150_000
    );
}

#[test]
fn an_ht_association_at_40_mhz_reaches_mcs7_at_40_mhz_with_the_short_guard_interval_both_support() {
    let fastest = |peer: &RatePeer| {
        let decode = control(peer, metric(60)).decode;
        (0..14)
            .map(|index| crate::rate_schedule::record(RateScheduleKind::Dot11N, index))
            .filter_map(|schedule| match decode.rate(schedule, Width::Mhz40) {
                PhyRate::Ht(rate) => Some(rate),
                _ => None,
            })
            .inspect(|rate| assert_eq!(rate.bandwidth(), PpduBandwidth::Mhz40))
            .max_by_key(|rate| PhyRate::Ht(*rate).data_rate())
            .expect("an HT schedule rate")
    };
    let short = fastest(&ht_peer_at_40_mhz(HtGuardInterval::Short));
    assert_eq!(short.mcs(), HtMcs::SINGLE_STREAM_MAX);
    assert!(short.short_gi());
    assert_eq!(PhyRate::Ht(short).data_rate().kbps(), 150_000);
    // A peer without the 40 MHz short guard interval gets the long one.
    let long = fastest(&ht_peer_at_40_mhz(HtGuardInterval::Normal));
    assert_eq!(long.mcs(), HtMcs::SINGLE_STREAM_MAX);
    assert!(!long.short_gi());
    assert_eq!(PhyRate::Ht(long).data_rate().kbps(), 135_000);
}

#[test]
fn retry_pressure_lowers_the_rate() {
    let mut control = control(&ht_peer_at_20_mhz(HtGuardInterval::Short), metric(60));
    let before = first(&control).data_rate();
    // Exchanges of ten attempts each add two to the retry pressure; past
    // six the controller moves to the next, slower schedule.
    for _ in 0..4 {
        control.alone_ended(
            at(1),
            NonZeroU16::new(10).unwrap(),
            MpduOutcome::Unacknowledged,
            None,
        );
    }
    assert!(first(&control).data_rate() < before);
}

#[test]
fn an_end_teaches_what_the_same_end_told_by_hand_does() {
    let peer = ht_peer_at_20_mhz(HtGuardInterval::Short);
    let (mut told, mut settled) = (control(&peer, metric(60)), control(&peer, metric(60)));
    for snr in [30, 18, 25] {
        settled.alone_left(at(1), NonZeroU16::MIN, &acked(Evidence::Measured(snr)));
        told.alone_ended(
            at(1),
            NonZeroU16::MIN,
            MpduOutcome::Acknowledged,
            Some(Snr::new(snr)),
        );
        assert_eq!(state(&settled), state(&told));
    }
    assert_eq!(settled.association().latest_ack_snr(), Some(Snr::new(25)));
    settled.alone_left(
        at(1),
        NonZeroU16::MIN,
        &acked(Evidence::StatusWithoutSample),
    );
    told.alone_ended(at(1), NonZeroU16::MIN, MpduOutcome::Acknowledged, None);
    settled.alone_left(
        at(1),
        NonZeroU16::MIN,
        &AloneLeft::<Evidence>::Delivered(SingleResponse::Unsolicited),
    );
    told.alone_ended(at(1), NonZeroU16::MIN, MpduOutcome::Acknowledged, None);
    assert_eq!(state(&settled), state(&told));
    let attempts = NonZeroU16::new(8).unwrap();
    for _ in 0..64 {
        settled.alone_left(at(1), attempts, &AloneLeft::<Evidence>::GivenUp);
        lost(&mut told, at(1), 8);
    }
    assert_eq!(state(&settled), state(&told));
    assert_eq!(first(&settled), first(&told));
}

#[test]
fn an_aggregates_end_that_says_nothing_of_the_channel_teaches_nothing() {
    let mut control = control(&ht_peer_at_20_mhz(HtGuardInterval::Short), metric(60));
    let before = state(&control);
    for outcome in [
        AggregateOutcome::<Evidence, ()>::Withdrawn,
        TxOutcome::Indeterminate(IndeterminateCause::KeyRefused),
        TxOutcome::Ended(AggregateEnd::CtsTimeout),
    ] {
        control.aggregate_settled(at(1), tally(4, 0), &outcome);
        assert_eq!(state(&control), before, "{outcome:?}");
    }
    // One transmission on the air does.
    control.alone_left(
        at(1),
        NonZeroU16::MIN,
        &acked(Evidence::StatusWithoutSample),
    );
    assert_ne!(state(&control), before);
}

#[test]
fn a_block_ack_without_a_sample_leaves_the_filter_and_still_counts_its_window() {
    let mut control = control(&ht_peer_at_20_mhz(HtGuardInterval::Short), metric(60));
    assert_eq!(control.association().filtered_ack_snr(), None);
    control.aggregate_settled(at(1_000), tally(4, 4), &block_acked(Evidence::Measured(30)));
    let filtered = control.association().filtered_ack_snr();
    let latest = control.association().latest_ack_snr();
    assert_eq!(latest, Some(Snr::new(30)));
    let before = std::format!("{:?}", control.association().ampdu_runtime());
    control.aggregate_settled(
        at(1_000),
        tally(4, 1),
        &block_acked(Evidence::StatusWithoutSample),
    );
    // Nor does one that no BlockAck answered.
    control.aggregate_settled(
        at(1_000),
        tally(4, 0),
        &TxOutcome::<AggregateEnd<Evidence, ()>>::Ended(AggregateEnd::AckTimeout),
    );
    assert_eq!(control.association().filtered_ack_snr(), filtered);
    assert_eq!(control.association().latest_ack_snr(), latest);
    assert_ne!(
        std::format!("{:?}", control.association().ampdu_runtime()),
        before
    );
    // A measured BlockAck moves the filter again.
    control.aggregate_settled(at(1_000), tally(4, 4), &block_acked(Evidence::Measured(10)));
    assert_ne!(control.association().filtered_ack_snr(), filtered);
}

#[test]
fn a_link_without_aggregates_has_their_walk_and_never_moves_it() {
    let mut control = control(&legacy_peer(), metric(60));
    let walk = std::format!("{:?}", control.association().ampdu_runtime());
    assert_eq!(control.aggregate(Width::Mhz20), first(&control));
    for turn in 1..64 {
        lost(&mut control, at(turn * 200_000), 8);
    }
    assert_eq!(
        std::format!("{:?}", control.association().ampdu_runtime()),
        walk
    );
}

/// An HE peer of MCS 0 to 11 with LDPC, on an association of AID 1.
fn he_peer() -> HePeer {
    he_peer_of([0xfd, 0xff])
}

/// The same peer with `map` as its Rx and its Tx HE-MCS Map (IEEE Std 802.11-2024,
/// 9.4.2.247.4).
fn he_peer_of(map: [u8; 2]) -> HePeer {
    he_peer_by(map, &HE_OPERATION)
}

/// The same in a network of `operation`.
fn he_peer_by(map: [u8; 2], operation: &[u8]) -> HePeer {
    he_peer_with(0x30, map, operation)
}

/// The same with `phy` as the second octet of its HE PHY Capabilities, whose bit 6 is the reception of one HE-LTF with
/// 0.8 us (IEEE Std 802.11-2024, 9.4.2.247.3).
fn he_peer_with(phy: u8, map: [u8; 2], operation: &[u8]) -> HePeer {
    use oer_protocols_ieee80211_wire::he::{parse_he_capabilities, parse_he_peer_state};
    let capability = [
        255, 22, 35, 0x03, 0x18, 0x9c, 0xca, 0x10, 0x80, 0x00, phy, 0x8a, 0x1b, 0x0d, 0xc0, 0x1f,
        0x00, 0x02, 0x82, 0x01, map[0], map[1], map[0], map[1],
    ];
    let state = parse_he_peer_state(operation).unwrap();
    HePeer {
        capabilities: parse_he_capabilities(&capability).unwrap(),
        extended_range_single_user_permitted: state.extended_range_single_user_permitted(),
    }
}

/// An HE Operation element of BSS color 5.
const HE_OPERATION: [u8; 9] = [255, 7, 36, 0, 0, 0, 5, 0xfd, 0xff];
