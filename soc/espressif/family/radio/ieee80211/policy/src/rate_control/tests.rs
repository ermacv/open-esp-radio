use super::*;

fn tally(attempted: u16, acknowledged: u16) -> BlockAckTally {
    BlockAckTally::new(NonZeroU16::new(attempted).unwrap(), acknowledged).unwrap()
}

/// The instant `micros` after the clock's epoch.
fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn state() -> RateControlState {
    RateControlState {
        retry_pressure: 4,
        transmissions: 10,
        exchanges: 20,
        completed: 30,
        judged: Judged::Share(SuccessShare(3)),
        evaluations: 0,
        evaluated: Last::Never,
        raised: Last::Never,
        lowered: Last::Never,
        raise_after: Duration::from_micros(1),
        current_schedule: RateScheduleState {
            reference: crate::rate_schedule::record(RateScheduleKind::Dot11N, 2),
            retry_limit: 7,
            standing: Standing::Trial,
        },
        fastest: place(0),
        floor_schedule: literal_schedule!(RateScheduleKind::Dot11N, 5),
    }
}

/// The two HE features the low-metric report reads.
const BOTH: HeLowMetricReportFeatures = HeLowMetricReportFeatures {
    dcm_receive: DcmReceive::Supported,
    extended_range_single_user_permitted: true,
};

/// The DCM receive alone.
const DCM_ONLY: HeLowMetricReportFeatures = HeLowMetricReportFeatures {
    dcm_receive: DcmReceive::Supported,
    extended_range_single_user_permitted: false,
};

#[test]
fn ack_snr_filter_matches_signed_blob_rounding() {
    let mut filter = AckSnrFilter::new();
    assert_eq!(filter.latest(), None);
    assert_eq!(filter.filtered(), None);

    filter.update(AckSnrFilter::UNMEASURED);
    assert_eq!(filter, AckSnrFilter::new());

    // The first valid sample is retained, while the first midpoint is
    // exactly zero because the preceding sample was the sentinel.
    filter.update(Snr::new(-21));
    assert_eq!(filter.latest(), Some(Snr::new(-21)));
    assert_eq!(filter.filtered(), Some(Snr::new(0)));

    // (-21 + -22) >> 1 is -22 (arithmetic shift), then
    // (3 * 0 + -22) / 4 is -5 (signed division toward zero).
    filter.update(Snr::new(-22));
    assert_eq!(filter.latest(), Some(Snr::new(-22)));
    assert_eq!(filter.filtered(), Some(Snr::new(-5)));

    // (-22 + 19) >> 1 is -2; (-15 + -2) / 4 is -4.
    filter.update(Snr::new(19));
    assert_eq!(filter.latest(), Some(Snr::new(19)));
    assert_eq!(filter.filtered(), Some(Snr::new(-4)));
}

#[test]
fn association_installs_selected_schedule_as_owned_runtime_state() {
    let mut association = StaRateControlAssociation::new(StaRateControlAssociationInput {
        phy: StaRateControlPhy::He,
        link_metric: metric(70),
        p2p: Peering::Infrastructure,
        peer_highest_rate: None,
        long_range_rates: LongRangeRates::Absent,
        he_low_metric_report: HeLowMetricReportFeatures::default(),
    });
    assert_eq!(
        association.current_schedule(),
        crate::rate_schedule::record(RateScheduleKind::Dot11Ax, 1)
    );
    assert_eq!(
        association.runtime.current_schedule.retry_limit,
        schedule_state(association.current_schedule()).retry_limit
    );

    association.runtime.retry_pressure = 6;
    let update = association.update_tx_per(at(1), 5);
    assert_eq!(
        update.schedule,
        ScheduleSelection::Selected(crate::rate_schedule::record(RateScheduleKind::Dot11Ax, 2))
    );
    assert_eq!(
        association.current_schedule(),
        crate::rate_schedule::record(RateScheduleKind::Dot11Ax, 2)
    );
}

#[test]
fn retry_bands_match_the_pinned_transition() {
    let mut low = state();
    assert_eq!(
        low.update_tx_per(at(1), 2).schedule,
        ScheduleSelection::Unchanged
    );
    assert_eq!(low.retry_pressure, 0);
    assert_eq!(low.exchanges, 21);
    assert_eq!(low.transmissions, 13);

    let mut middle = state();
    middle.update_tx_per(at(1), 4);
    assert_eq!(middle.retry_pressure, 4);

    let mut high = state();
    high.update_tx_per(at(1), 6);
    assert_eq!(high.retry_pressure, 5);

    let mut very_high = state();
    very_high.update_tx_per(at(1), 8);
    assert_eq!(very_high.retry_pressure, 6);
    // retry_limit < retries selects retry_limit + 2, not retries + 1.
    assert_eq!(very_high.transmissions, 19);
}

#[test]
fn large_counters_are_rescaled_before_accumulation() {
    let mut value = state();
    value.exchanges = 0x01ff_ffff;
    value.transmissions = 100;
    value.update_tx_per(at(1), 0);
    assert_eq!(value.exchanges, 0x0100_0000);
    assert_eq!(value.transmissions, 51);
}

#[test]
fn pressure_threshold_clears_state_and_advances_schedule() {
    let mut value = state();
    value.retry_pressure = 6;
    let update = value.update_tx_per(Instant::from_micros(1), 5);
    assert_eq!(
        update.schedule,
        ScheduleSelection::Selected(crate::rate_schedule::record(RateScheduleKind::Dot11N, 3))
    );
    assert_eq!(value.retry_pressure, 0);
    assert_eq!(value.transmissions, 0);
    assert_eq!(value.exchanges, 0);
    assert_eq!(value.completed, 0);
    assert_eq!(value.raise_after, RAISE_AFTER);
    assert_eq!(value.judged, Judged::Unjudged);
    assert_eq!(value.lowered, Last::At(at(1)));
    assert_eq!(value.current_schedule.standing, Standing::Settled);
}

/// `rcLowerSched`: the walk ends at the floor, whether it reaches it, stands
/// on it or began past it, and never leaves the floor's arena.
#[test]
fn the_walk_steps_to_the_floor_and_stays_there() {
    let at = |index| crate::rate_schedule::record(RateScheduleKind::Dot11N, index);
    for (current, floor, next) in [
        (0, 5, 1),
        (4, 5, 5),
        (5, 5, 5),
        (9, 5, 5),
        (12, 13, 13),
        (13, 13, 13),
    ] {
        let mut value = state();
        value.retry_pressure = 6;
        value.floor_schedule = at(floor);
        value.current_schedule.reference = at(current);
        assert_eq!(
            value.update_tx_per(Instant::from_micros(1), 5).schedule,
            ScheduleSelection::Selected(at(next)),
            "{current} toward {floor}"
        );
    }
}

/// The penalty of a result: its count, or two past the limit past it, each an
/// octet.
#[test]
fn a_penalty_is_the_vendor_s_octet() {
    for (limit, retries, penalty) in [
        (7, 7, 8),
        (7, 8, 9),
        (7, 20, 9),
        (255, 255, 0),
        (255, 256, 1),
        (7, u32::MAX, 9),
    ] {
        let mut value = state();
        value.current_schedule.retry_limit = limit;
        value.transmissions = 0;
        value.retry_pressure = 0;
        value.update_tx_per(at(1), retries);
        assert_eq!(value.transmissions, penalty, "{retries} of {limit}");
    }
}

#[test]
fn byte_pressure_wrap_is_preserved() {
    let mut value = state();
    value.retry_pressure = 0xff;
    value.update_tx_per(at(1), 8);
    assert_eq!(value.retry_pressure, 1);
}

#[test]
fn beamforming_policy_has_three_exact_modes() {
    assert_eq!(
        beamforming_report_rate_for_metric(metric(14), BOTH),
        BeamformingReportRate::LowestIndex
    );
    assert_eq!(
        beamforming_report_rate_for_metric(metric(13), BOTH),
        BeamformingReportRate::DcmExtendedRange
    );
    assert_eq!(
        beamforming_report_rate_for_metric(metric(13), DCM_ONLY),
        BeamformingReportRate::Ofdm6M
    );
}

/// A link's metric of `db` dB.
fn metric(db: i8) -> LinkMetric {
    LinkMetric::new(
        oer_protocols_ieee80211_wire::power::Dbm::new(db),
        oer_protocols_ieee80211_wire::power::Dbm::new(0),
    )
}

/// The place `index` in an arena.
fn place(index: u8) -> RecordIndex {
    RecordIndex::try_from_byte(index).unwrap()
}

fn selection_input(phy: StaRateControlPhy) -> PhyModeSelectionInput {
    PhyModeSelectionInput {
        phy,
        metric: metric(20),
        p2p: Peering::Infrastructure,
        peer_highest_rate: None,
        long_range_rates: LongRangeRates::Absent,
    }
}

#[test]
fn highest_rate_tables_match_recovered_boundaries() {
    use StaRateControlPhy::{Dot11B, Dot11G, He, Ht};
    for (phy, rate, index) in [
        (Dot11B, Some(2), 3),
        (Dot11B, Some(22), 0),
        (Dot11G, Some(12), 7),
        (Dot11G, Some(108), 0),
        (Ht, Some(13), 8),
        (Ht, Some(144), 0),
        (He, Some(17), 9),
        (He, Some(229), 0),
        (Ht, None, 1),
    ] {
        let selected = highest_rate_schedule(PhyModeSelectionInput {
            peer_highest_rate: rate.map(StaRateControlPeerHighestRate),
            ..selection_input(phy)
        });
        assert_eq!(selected.index(), place(index));
    }
}

#[test]
fn typed_he_peer_maximum_covers_the_complete_mcs0_to_mcs9_table() {
    let expected = [17, 34, 51, 68, 104, 137, 154, 172, 206, 229];
    for (mcs, expected) in expected.into_iter().enumerate() {
        let mcs = HeMcs::new(mcs as u8).unwrap();
        assert_eq!(
            StaRateControlPeerHighestRate::he20_one_spatial_stream(mcs).vendor_half_mbps(),
            expected
        );
    }
}

#[test]
fn ampdu_thresholds_match_the_he_mcs9_oracle_endpoints() {
    let (code, snr) = (RateCode::new(0x19), Some(Snr::new(75)));
    assert_eq!(rssi_margin(code, snr).parts(), 32);
    assert_eq!(ampdu_up_threshold(code, snr).parts(), 89);
    assert_eq!(ampdu_down_threshold(code, snr).parts(), 82);
    let code = RateCode::new(0x23);
    assert_eq!(rssi_margin(code, None).parts(), 0);
    assert_eq!(ampdu_up_threshold(code, None).parts(), 121);
    assert_eq!(ampdu_down_threshold(code, None).parts(), 114);
}

#[test]
fn ampdu_owner_promotes_after_two_clean_vendor_windows() {
    let mut state =
        AmpduRateControlState::new(literal_schedule!(RateScheduleKind::Dot11Ax, 1), place(0));
    assert_eq!(
        state.current_schedule(),
        literal_schedule!(RateScheduleKind::Dot11Ax, 1)
    );
    assert_eq!(
        state.observe_block_ack(at(600_000), tally(500, 500), Some(Snr::new(75)), &mut {
            RAISE_AFTER
        }),
        AmpduRateDecision::Retain {
            raw_success_ratio: SuccessShare(128),
            filtered_success_ratio: SuccessShare(110),
        }
    );
    assert_eq!(
        state.observe_block_ack(at(700_001), tally(500, 500), Some(Snr::new(75)), &mut {
            RAISE_AFTER
        }),
        AmpduRateDecision::Promote {
            from: literal_schedule!(RateScheduleKind::Dot11Ax, 1),
            to: literal_schedule!(RateScheduleKind::Dot11Ax, 0),
            raw_success_ratio: SuccessShare(128),
            filtered_success_ratio: SuccessShare(114),
        }
    );
    assert_eq!(
        state.current_schedule(),
        literal_schedule!(RateScheduleKind::Dot11Ax, 0)
    );
    assert_eq!(state.filtered_success_ratio(), None);
}

#[test]
fn ampdu_owner_lowers_only_after_two_filtered_bad_windows() {
    let mut state =
        AmpduRateControlState::new(literal_schedule!(RateScheduleKind::Dot11Ax, 0), place(0));
    assert!(matches!(
        state.observe_block_ack(at(100_001), tally(500, 0), Some(Snr::new(75)), &mut {
            RAISE_AFTER
        }),
        AmpduRateDecision::Retain {
            filtered_success_ratio: SuccessShare(93),
            ..
        }
    ));
    assert!(matches!(
        state.observe_block_ack(at(200_002), tally(500, 0), Some(Snr::new(75)), &mut {
            RAISE_AFTER
        }),
        AmpduRateDecision::Retain {
            filtered_success_ratio: SuccessShare(69),
            ..
        }
    ));
    assert_eq!(
        state.observe_block_ack(at(300_003), tally(500, 0), Some(Snr::new(75)), &mut {
            RAISE_AFTER
        }),
        AmpduRateDecision::Lower {
            from: literal_schedule!(RateScheduleKind::Dot11Ax, 0),
            to: literal_schedule!(RateScheduleKind::Dot11Ax, 1),
            raw_success_ratio: SuccessShare(0),
            filtered_success_ratio: SuccessShare(51),
        }
    );
}

#[test]
fn ampdu_owner_accepts_checked_counts_without_a_post_mutation_error() {
    let mut state =
        AmpduRateControlState::new(literal_schedule!(RateScheduleKind::Dot11Ax, 0), place(0));
    let mut wait = RAISE_AFTER;
    // The first is long behind an evaluation that never was; the next is not.
    let first = state.observe_block_ack(at(10), tally(16, 16), None, &mut wait);
    assert!(matches!(first, AmpduRateDecision::Retain { .. }));
    assert_eq!(
        state.observe_block_ack(at(11), tally(16, 16), None, &mut wait),
        AmpduRateDecision::Accumulating
    );
    let decision = state.observe_block_ack(at(12), tally(u16::MAX, u16::MAX), None, &mut wait);
    assert!(matches!(
        decision,
        AmpduRateDecision::Retain {
            raw_success_ratio: SuccessShare(128),
            ..
        }
    ));
}

#[test]
fn ampdu_initial_rate_uses_the_vendor_index_eight_floor() {
    let association = StaRateControlAssociation::new(StaRateControlAssociationInput {
        phy: StaRateControlPhy::He,
        link_metric: metric(8),
        p2p: Peering::Infrastructure,
        peer_highest_rate: None,
        long_range_rates: LongRangeRates::Absent,
        he_low_metric_report: HeLowMetricReportFeatures::default(),
    });
    assert_eq!(
        association.current_schedule(),
        literal_schedule!(RateScheduleKind::Dot11Ax, 13)
    );
    assert_eq!(
        association.current_ampdu_schedule(),
        Some(literal_schedule!(RateScheduleKind::Dot11Ax, 8))
    );
}

#[test]
fn phy_mode_selector_covers_legacy_p2p_ht_he_and_lora() {
    let dot11b = select_phy_mode(selection_input(StaRateControlPhy::Dot11B));
    assert_eq!(
        dot11b.current,
        literal_schedule!(RateScheduleKind::Dot11B, 3)
    );
    assert_eq!(dot11b.floor.index(), place(3));
    assert_eq!(dot11b.schedule_count, 6);

    let mut dot11g_input = selection_input(StaRateControlPhy::Dot11G);
    dot11g_input.metric = metric(12);
    dot11g_input.p2p = Peering::PeerToPeer;
    let dot11g = select_phy_mode(dot11g_input);
    assert_eq!(
        dot11g.current,
        literal_schedule!(RateScheduleKind::P2pDot11G, 5)
    );
    assert_eq!(
        dot11g.secondary,
        literal_schedule!(RateScheduleKind::P2pDot11G, 7)
    );
    assert_eq!(dot11g.floor.index(), place(7));

    let mut ht_input = selection_input(StaRateControlPhy::Ht);
    ht_input.metric = metric(8);
    let ht = select_phy_mode(ht_input);
    assert_eq!(ht.current, literal_schedule!(RateScheduleKind::Dot11N, 11));
    assert_eq!(
        ht.ampdu.map(|record| schedule_state(record).rate),
        Some(RateCode::new(0x10))
    );

    let mut he_input = selection_input(StaRateControlPhy::He);
    he_input.metric = metric(8);
    he_input.long_range_rates = LongRangeRates::Present;
    let he = select_phy_mode(he_input);
    assert_eq!(he.current, literal_schedule!(RateScheduleKind::Dot11Ax, 13));
    assert_eq!(he.floor.index(), place(15));
    assert_eq!(
        he.ampdu.map(|record| schedule_state(record).rate),
        Some(RateCode::new(0x12))
    );
    assert_eq!(he.fallback, literal_schedule!(RateScheduleKind::Lora, 1));

    let lora = select_phy_mode(selection_input(StaRateControlPhy::Lora));
    assert_eq!(lora.current, literal_schedule!(RateScheduleKind::Lora, 0));
    assert_eq!(lora.schedule_count, 2);
}

#[test]
fn associated_he_owner_joins_schedule_and_report_rate_without_c_layout() {
    let association = StaRateControlAssociation::new(StaRateControlAssociationInput {
        phy: StaRateControlPhy::He,
        link_metric: metric(20),
        p2p: Peering::Infrastructure,
        peer_highest_rate: None,
        long_range_rates: LongRangeRates::Present,
        he_low_metric_report: HeLowMetricReportFeatures {
            dcm_receive: DcmReceive::Supported,
            extended_range_single_user_permitted: true,
        },
    });

    assert_eq!(
        association.current_schedule(),
        literal_schedule!(RateScheduleKind::Dot11Ax, 7)
    );
    assert_eq!(
        association.fallback_schedule(),
        literal_schedule!(RateScheduleKind::Lora, 1)
    );
    assert_eq!(association.maximum_schedule_index(), place(15));
    assert_eq!(association.schedule_count(), 16);
    assert_eq!(
        association
            .current_ampdu_schedule()
            .map(|record| schedule_state(record).rate),
        Some(RateCode::new(0x13))
    );
    assert_eq!(
        association.beamforming_report(),
        beamforming_report_rate_for_metric(metric(20), BOTH)
    );
}

#[test]
fn associated_he_owner_keeps_low_metric_feature_gates_explicit() {
    let mut input = StaRateControlAssociationInput {
        phy: StaRateControlPhy::He,
        link_metric: metric(8),
        p2p: Peering::Infrastructure,
        peer_highest_rate: Some(StaRateControlPeerHighestRate::he20_one_spatial_stream(
            HeMcs::new(9).unwrap(),
        )),
        long_range_rates: LongRangeRates::Absent,
        he_low_metric_report: HeLowMetricReportFeatures::default(),
    };
    let ordinary = StaRateControlAssociation::new(input);
    assert_eq!(
        ordinary.current_schedule(),
        literal_schedule!(RateScheduleKind::Dot11Ax, 0)
    );
    assert_eq!(
        ordinary.beamforming_report(),
        beamforming_report_rate_for_metric(metric(8), HeLowMetricReportFeatures::default())
    );

    input.he_low_metric_report = HeLowMetricReportFeatures {
        dcm_receive: DcmReceive::Supported,
        extended_range_single_user_permitted: true,
    };
    assert_eq!(
        StaRateControlAssociation::new(input).beamforming_report(),
        beamforming_report_rate_for_metric(metric(8), BOTH)
    );
}

#[test]
fn a_link_s_metric_is_the_vendor_s_signed_byte_subtraction() {
    use oer_protocols_ieee80211_wire::power::Dbm;
    let metric = |rssi, floor| LinkMetric::new(Dbm::new(rssi), Dbm::new(floor)).db();
    assert_eq!(metric(-30, -96), 66);
    assert_eq!(metric(100, -100), -56);
}

#[test]
fn recovered_rate_callbacks_and_ampdu_table_are_finite() {
    let index =
        |map, code| rate_to_schedule_index(map, RateCode::new(code)).map(RecordIndex::to_u8);
    assert_eq!(index(RateIndexMap::Dot11B, 0), Some(3));
    assert_eq!(index(RateIndexMap::Dot11B, 42), Some(4));
    assert_eq!(index(RateIndexMap::Dot11G, 15), Some(6));
    // Long-range codes select the 802.11g arena's long-range records.
    assert_eq!(index(RateIndexMap::Dot11G, 0x29), Some(12));
    assert_eq!(index(RateIndexMap::Dot11G, 0x2a), Some(11));
    assert_eq!(index(RateIndexMap::Dot11N, 0x21), Some(0));
    assert_eq!(index(RateIndexMap::Dot11N, 0x29), Some(13));
    assert_eq!(index(RateIndexMap::Dot11Ax, 0x23), Some(0));
    assert_eq!(index(RateIndexMap::Dot11Ax, 0x2a), Some(14));
    assert_eq!(index(RateIndexMap::Lora, 0x28), None);
}

fn association(phy: StaRateControlPhy, p2p: Peering) -> StaRateControlAssociation {
    StaRateControlAssociation::new(StaRateControlAssociationInput {
        phy,
        link_metric: metric(70),
        p2p,
        peer_highest_rate: None,
        long_range_rates: LongRangeRates::Absent,
        he_low_metric_report: HeLowMetricReportFeatures::default(),
    })
}

#[test]
fn non_data_frames_use_the_association_control_schedule() {
    let basic_ofdm = crate::rate_schedule::record(RateScheduleKind::BasicOfdm, 0);
    for phy in [
        StaRateControlPhy::Dot11G,
        StaRateControlPhy::Ht,
        StaRateControlPhy::He,
    ] {
        assert_eq!(
            association(phy, Peering::Infrastructure).control_schedule(),
            basic_ofdm
        );
    }
    assert_eq!(
        association(StaRateControlPhy::Dot11B, Peering::Infrastructure).control_schedule(),
        DEFAULT_CONTROL_SCHEDULE
    );
    assert_eq!(
        association(StaRateControlPhy::Dot11G, Peering::PeerToPeer).control_schedule(),
        crate::rate_schedule::record(RateScheduleKind::P2pDot11G, 7)
    );
    assert_eq!(
        association(StaRateControlPhy::He, Peering::PeerToPeer).control_schedule(),
        DEFAULT_CONTROL_SCHEDULE
    );
}

mod seam {
    use oer_protocols_ieee80211_contracts_lower_mac::{BlockAckSnr, LinkMetric, SnrSample};

    /// BlockAck evidence named by its hardware condition, as the S31's is.
    enum Evidence {
        Measured(i8),
        StatusWithoutSample,
    }

    impl BlockAckSnr for Evidence {
        fn snr_sample(&self) -> SnrSample {
            match *self {
                Self::Measured(snr) => SnrSample::Measured(snr),
                Self::StatusWithoutSample => SnrSample::Unmeasured,
            }
        }
    }
    use oer_protocols_ieee80211_core_upper_mac::rate_control::{
        AmpduUnavailable, MpduOutcome, RateControl, RatePeer,
    };
    use oer_protocols_ieee80211_wire::{
        ht::ht_peer_capabilities,
        phy::{HtMcs, PhyRate, PpduBandwidth},
    };

    use super::{NonZeroU16, tally};

    use super::super::{EspressifRateControl, RateScheduleKind, schedule_state};

    /// An HT20 peer, with or without the 20 MHz short guard
    /// interval.
    fn ht_peer_at_20_mhz(gi: oer_protocols_ieee80211_wire::phy::HtGuardInterval) -> RatePeer {
        let mut element = [0_u8; 28];
        element[..6].copy_from_slice(&[
            45,
            26,
            if gi == oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short {
                0x20
            } else {
                0
            },
            0,
            0x17,
            0xff,
        ]);
        RatePeer {
            phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::Ht { width: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20 }.mode(),
            legacy_rates:
                oer_protocols_ieee80211_core_upper_mac::rate_control::NegotiatedLegacyRates::from_rate_elements(
                    &[2, 4, 11, 22, 12, 18, 24, 36],
                    &[48, 72, 96, 108],
                )
                .unwrap(),
            ht_capabilities: ht_peer_capabilities(&element),
            he_capabilities: None,
            he_peer_state: None,
        }
    }

    /// The metric of a frame `db` dB over the noise floor.
    fn metric(db: i8) -> LinkMetric {
        LinkMetric::new(
            oer_protocols_ieee80211_wire::power::Dbm::new(db),
            oer_protocols_ieee80211_wire::power::Dbm::new(0),
        )
    }

    #[test]
    fn a_weaker_link_starts_at_a_slower_rate() {
        let peer = ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short);
        let weakest = EspressifRateControl::for_peer((), &peer, metric(i8::MIN));
        let strong = EspressifRateControl::for_peer((), &peer, metric(60));
        assert!(weakest.mpdu_rate().nominal_kbps() < strong.mpdu_rate().nominal_kbps());
    }

    #[test]
    fn every_ht_schedule_rate_takes_the_short_guard_interval_exactly_where_the_peer_supports_it() {
        let with = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short),
            metric(60),
        )
        .decode;
        let without = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal),
            metric(60),
        )
        .decode;
        let mut long_in_schedule = 0;
        for index in 0..14 {
            let schedule = crate::rate_schedule::record(RateScheduleKind::Dot11N, index);
            let raw = crate::rate_code::phy_rate(
                schedule.kind(),
                schedule_state(schedule).rate,
                PpduBandwidth::Mhz20,
                oer_protocols_ieee80211_wire::phy::HeGiLtf::Ltf2xGi800Ns,
            );
            if let Some(PhyRate::Ht(rate)) = raw {
                let (PhyRate::Ht(short), PhyRate::Ht(long)) =
                    (with.rate(schedule), without.rate(schedule))
                else {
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
        let decode = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_40_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short),
            metric(60),
        )
        .decode;
        let schedule = crate::rate_schedule::record(RateScheduleKind::Dot11N, 1);
        assert_eq!(decode.rate(schedule).nominal_kbps(), 150_000);
    }

    /// An HT40 peer, with or without the 40 MHz short guard interval.
    fn ht_peer_at_40_mhz(gi40: oer_protocols_ieee80211_wire::phy::HtGuardInterval) -> RatePeer {
        let mut element = [0_u8; 28];
        // Supported Channel Width Set, SM power save disabled and the 20 MHz
        // short guard interval; the 40 MHz one on request.
        let info = if gi40 == oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short {
            0x6e
        } else {
            0x2e
        };
        element[..6].copy_from_slice(&[45, 26, info, 0, 0x17, 0xff]);
        RatePeer {
            phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::Ht {
                width: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz40,
            }
            .mode(),
            ht_capabilities: ht_peer_capabilities(&element),
            ..ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short)
        }
    }

    #[test]
    fn an_ht_association_at_40_mhz_reaches_mcs7_at_40_mhz_with_the_short_guard_interval_both_support()
     {
        let fastest = |peer: &RatePeer| {
            let decode = EspressifRateControl::for_peer((), peer, metric(60)).decode;
            (0..14)
                .map(|index| crate::rate_schedule::record(RateScheduleKind::Dot11N, index))
                .filter_map(|schedule| match decode.rate(schedule) {
                    PhyRate::Ht(rate) => Some(rate),
                    _ => None,
                })
                .inspect(|rate| assert_eq!(rate.bandwidth(), PpduBandwidth::Mhz40))
                .max_by_key(|rate| PhyRate::Ht(*rate).nominal_kbps())
                .expect("an HT schedule rate")
        };
        let short = fastest(&ht_peer_at_40_mhz(
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short,
        ));
        assert_eq!(short.mcs(), HtMcs::SINGLE_STREAM_MAX);
        assert!(short.short_gi());
        assert_eq!(PhyRate::Ht(short).nominal_kbps(), 150_000);
        // A peer without the 40 MHz short guard interval gets the long one.
        let long = fastest(&ht_peer_at_40_mhz(
            oer_protocols_ieee80211_wire::phy::HtGuardInterval::Normal,
        ));
        assert_eq!(long.mcs(), HtMcs::SINGLE_STREAM_MAX);
        assert!(!long.short_gi());
        assert_eq!(PhyRate::Ht(long).nominal_kbps(), 135_000);
    }

    #[test]
    fn retry_pressure_lowers_the_rate() {
        let mut control = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short),
            metric(60),
        );
        let before = control.mpdu_rate().nominal_kbps();
        // Exchanges of ten attempts each add two to the retry pressure; past
        // six the controller moves to the next, slower schedule.
        for _ in 0..4 {
            control.observe_mpdu(
                oer_portable_time_values::Instant::from_micros(1),
                NonZeroU16::new(10).unwrap(),
                MpduOutcome::Unacknowledged,
                None,
            );
        }
        assert!(control.mpdu_rate().nominal_kbps() < before);
    }

    #[test]
    fn a_block_ack_s_ack_snr_feeds_the_filter() {
        let mut control = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short),
            metric(60),
        );
        assert_eq!(control.association().filtered_ack_snr(), None);
        assert_eq!(
            control.observe_ampdu(
                oer_portable_time_values::Instant::from_micros(1_000),
                tally(4, 4),
                &Evidence::Measured(30)
            ),
            Ok(())
        );
        assert!(control.association().filtered_ack_snr().is_some());
    }

    #[test]
    fn a_block_ack_without_a_sample_leaves_the_filter_and_still_counts_its_window() {
        let mut control = EspressifRateControl::for_peer(
            (),
            &ht_peer_at_20_mhz(oer_protocols_ieee80211_wire::phy::HtGuardInterval::Short),
            metric(60),
        );
        let now = oer_portable_time_values::Instant::from_micros(1_000);
        assert_eq!(
            control.observe_ampdu(now, tally(4, 4), &Evidence::Measured(30)),
            Ok(())
        );
        let filtered = control.association().filtered_ack_snr();
        let latest = control.association().latest_ack_snr();
        assert_eq!(
            control.observe_ampdu(now, tally(4, 1), &Evidence::StatusWithoutSample),
            Ok(())
        );
        assert_eq!(control.association().filtered_ack_snr(), filtered);
        assert_eq!(control.association().latest_ack_snr(), latest);
        // A measured BlockAck moves the filter again.
        assert_eq!(
            control.observe_ampdu(now, tally(4, 4), &Evidence::Measured(10)),
            Ok(())
        );
        assert_ne!(control.association().filtered_ack_snr(), filtered);
    }

    #[test]
    fn an_unavailable_aggregate_controller_returns_the_refusal_without_mutation() {
        let peer = RatePeer {
            phy: oer_protocols_ieee80211_core_upper_mac::phy_mode::NegotiatedPhy::NonHt.mode(),
            legacy_rates:
                oer_protocols_ieee80211_core_upper_mac::rate_control::NegotiatedLegacyRates::from_rate_elements(
                    &[2, 4, 11, 22, 12, 18, 24, 36],
                    &[48, 72, 96, 108],
                )
                .unwrap(),
            ht_capabilities: None,
            he_capabilities: None,
            he_peer_state: None,
        };
        let mut control = EspressifRateControl::for_peer((), &peer, metric(60));
        let before = control.ampdu_rate();
        assert_eq!(
            control.observe_ampdu(
                oer_portable_time_values::Instant::from_micros(1_000),
                tally(4, 4),
                &Evidence::Measured(30)
            ),
            Err(AmpduUnavailable)
        );
        assert_eq!(control.association().filtered_ack_snr(), None);
        assert_eq!(control.ampdu_rate(), before);
    }
}

/// Every selection branch retains valid records: all link metrics, each PHY,
/// the P2P and long range flags, every named peer rate and representatives of
/// unknown rates.
#[test]
fn phy_mode_selection_indices_stay_inside_their_tables() {
    const RATES: [u32; 35] = [
        0,
        2,
        4,
        11,
        22,
        12,
        18,
        24,
        36,
        48,
        72,
        96,
        108,
        13,
        26,
        39,
        52,
        78,
        104,
        117,
        130,
        144,
        17,
        34,
        51,
        68,
        137,
        154,
        172,
        206,
        229,
        1,
        3,
        255,
        u32::MAX,
    ];
    let mut inputs = 0_u32;
    for phy in [
        StaRateControlPhy::Dot11B,
        StaRateControlPhy::Dot11G,
        StaRateControlPhy::Ht,
        StaRateControlPhy::He,
        StaRateControlPhy::Lora,
    ] {
        for db in i8::MIN..=i8::MAX {
            for flags in 0..4_u8 {
                for rate in RATES.map(Some).into_iter().chain([None]) {
                    let selection = select_phy_mode(PhyModeSelectionInput {
                        phy,
                        metric: metric(db),
                        p2p: if flags & 1 != 0 {
                            Peering::PeerToPeer
                        } else {
                            Peering::Infrastructure
                        },
                        peer_highest_rate: rate.map(StaRateControlPeerHighestRate),
                        long_range_rates: if flags & 2 != 0 {
                            LongRangeRates::Present
                        } else {
                            LongRangeRates::Absent
                        },
                    });
                    for schedule in [
                        selection.current,
                        selection.secondary,
                        selection.fallback,
                        selection.floor,
                    ] {
                        assert!(
                            schedule.index().get()
                                < crate::rate_schedule::record_count(schedule.kind())
                        );
                    }
                    // The walk's arena is one, and every record it
                    // starts from lies no later than its floor.
                    assert_eq!(selection.current.kind(), selection.floor.kind());
                    assert!(selection.current.index() <= selection.floor.index());
                    // The A-MPDU walk begins at the current record, or at
                    // the vendor's floor of it.
                    assert_eq!(
                        selection
                            .ampdu
                            .map(|record| (record.kind(), record.index())),
                        matches!(phy, StaRateControlPhy::Ht | StaRateControlPhy::He).then(|| (
                            selection.current.kind(),
                            selection
                                .current
                                .index()
                                .min(AmpduRateControlState::VENDOR_AMPDU_FLOOR_INDEX)
                        ))
                    );
                    inputs += 1;
                }
            }
        }
    }
    assert_eq!(inputs, 5 * 256 * 4 * 36);
}

/// In every table the last record's rate is no faster than any other record's.
/// The vendor's Long Range codes have no portable rate and count at their nominal rates,
/// `wifi_phy_rate_t`'s `WIFI_PHY_RATE_LORA_250K` (`0x29`) and
/// `WIFI_PHY_RATE_LORA_500K` (`0x2a`).
#[test]
fn the_last_record_of_every_table_is_the_slowest() {
    const KINDS: [RateScheduleKind; 9] = [
        RateScheduleKind::BarOfdm,
        RateScheduleKind::BasicOfdm,
        RateScheduleKind::Dot11Ax,
        RateScheduleKind::Dot11B,
        RateScheduleKind::Dot11G,
        RateScheduleKind::Dot11N,
        RateScheduleKind::Lora,
        RateScheduleKind::P2pDot11G,
        RateScheduleKind::P2pDot11N,
    ];
    let kbps = |kind, index| {
        let code = schedule_state(crate::rate_schedule::record(kind, index)).rate;
        match code.get() {
            0x29 => return 250,
            0x2a => return 500,
            _ => {}
        }
        crate::rate_code::phy_rate(
            kind,
            code,
            PpduBandwidth::Mhz20,
            oer_protocols_ieee80211_wire::phy::HeGiLtf::Ltf2xGi800Ns,
        )
        .map(|rate| rate.nominal_kbps())
        .unwrap_or_else(|| panic!("{kind:?} record {index} code {code:?} has no rate"))
    };
    for kind in KINDS {
        let last = (crate::rate_schedule::record_count(kind) - 1) as u8;
        for index in 0..last {
            assert!(
                kbps(kind, last) <= kbps(kind, index),
                "{kind:?}: record {index} is slower than the last"
            );
        }
    }
}

#[test]
fn a_dot11g_link_begins_at_its_metric_s_record() {
    for (db, index) in [
        (11, 10),
        (12, 5),
        (16, 5),
        (17, 3),
        (21, 3),
        (22, 2),
        (29, 2),
        (30, 0),
    ] {
        let mut input = selection_input(StaRateControlPhy::Dot11G);
        input.metric = metric(db);
        let selection = select_phy_mode(input);
        assert_eq!(selection.current.kind(), RateScheduleKind::Dot11G);
        assert_eq!(selection.current.index(), place(index), "metric {db}");
    }
}

#[test]
fn a_peer_to_peer_ht_link_begins_no_later_than_record_seven() {
    for (db, index) in [(8, 7), (11, 7), (13, 7), (16, 6), (21, 5)] {
        let mut input = selection_input(StaRateControlPhy::Ht);
        input.metric = metric(db);
        input.p2p = Peering::PeerToPeer;
        assert_eq!(
            select_phy_mode(input).current,
            crate::rate_schedule::record(RateScheduleKind::Dot11N, index),
            "metric {db}"
        );
    }
}

#[test]
fn a_dot11b_link_begins_at_the_peer_s_highest_record_when_it_is_known() {
    let mut input = selection_input(StaRateControlPhy::Dot11B);
    input.peer_highest_rate = Some(StaRateControlPeerHighestRate(11));
    assert_eq!(
        select_phy_mode(input).current,
        literal_schedule!(RateScheduleKind::Dot11B, 1)
    );
}

/// `rssi_margin`: three halves of what the SNR has over the rate's reference,
/// in an octet, at most 32.
#[test]
fn a_margin_is_three_halves_of_the_snr_over_its_reference() {
    // MCS 0 of HT, whose reference is 8.
    for (snr, margin) in [(8, 0), (9, 0), (10, 3), (11, 3), (28, 30), (30, 32)] {
        let share = rssi_margin(RateCode::new(0x10), Some(Snr::new(snr)));
        assert_eq!(share.parts(), margin, "SNR {snr}");
    }
    // Below zero it is above no need, down to the least there is.
    for snr in [-1, -66, i8::MIN] {
        let share = rssi_margin(RateCode::new(0x10), Some(Snr::new(snr)));
        assert_eq!(share, SuccessShare::NONE, "SNR {snr}");
    }
}

/// A hundred ends of one exchange each, every exchange with `retries`, a
/// millisecond apart from `from` on; the instant of the last.
fn hundred(state: &mut RateControlState, from: u64, retries: u32, snr: Option<Snr>) -> u64 {
    let mut now = from;
    for _ in 0..100 {
        now += 1_300;
        state.update_tx_per(at(now), retries);
        state.evaluate(at(now), snr, None);
    }
    now
}

fn on(kind: RateScheduleKind, index: u8) -> RateControlState {
    RateControlState::new(
        crate::rate_schedule::record(kind, index),
        place(0),
        crate::rate_schedule::record(kind, 11),
    )
}

/// The property that the vendor's port failed: on a channel that carries every
/// rate, the fastest is reached from any record, in a bounded time.
#[test]
fn a_rate_of_frames_sent_alone_rises_to_the_fastest_on_a_good_channel() {
    for kind in [RateScheduleKind::Dot11N, RateScheduleKind::Dot11Ax] {
        for from in 1..=10 {
            let mut state = on(kind, from);
            let mut now = 0;
            let mut rounds = 0;
            while state.current_schedule.reference.index() != place(0) {
                now = hundred(&mut state, now, 0, None);
                rounds += 1;
                assert!(rounds < 80, "{kind:?} from {from}");
            }
        }
    }
}

/// And it never leaves what the peer takes.
#[test]
fn a_rate_does_not_rise_past_the_peer_s_fastest() {
    let mut state = on(RateScheduleKind::Dot11Ax, 5);
    state.fastest = place(3);
    let mut now = 0;
    for _ in 0..100 {
        now = hundred(&mut state, now, 0, None);
    }
    assert_eq!(state.current_schedule.reference.index(), place(3));
}

#[test]
fn an_evaluation_takes_a_hundred_ends_and_an_eighth_of_a_second() {
    let mut state = on(RateScheduleKind::Dot11N, 4);
    state.evaluated = Last::At(at(1_000_000));
    // Ninety-nine ends, whatever the time.
    for _ in 0..99 {
        state.update_tx_per(at(1_000_000), 0);
    }
    state.evaluate(at(9_000_000), None, None);
    assert_eq!(state.judged, Judged::Unjudged);
    // A hundred, but no eighth of a second.
    state.update_tx_per(at(1_000_000), 0);
    state.evaluate(at(1_124_999), None, None);
    assert_eq!(state.judged, Judged::Unjudged);
    state.evaluate(at(1_125_000), None, None);
    assert!(matches!(state.judged, Judged::Share(_)));
    assert_eq!((state.completed, state.exchanges), (0, 0));
}

/// A state whose next evaluation finds `share` parts, near enough.
fn judged(standing: Standing, index: u8, share: u8) -> RateControlState {
    let mut state = on(RateScheduleKind::Dot11N, index);
    state.current_schedule.standing = standing;
    state.judged = Judged::Share(SuccessShare(share));
    state.completed = 100;
    state.exchanges = u32::from(share);
    state.transmissions = 128;
    state.evaluated = Last::At(at(0));
    state
}

#[test]
fn a_trial_that_fails_goes_back_and_waits_twice_as_long() {
    let mut state = judged(Standing::Trial, 1, 60);
    state.raised = Last::At(at(1_000_000));
    // Too near the raise to be lowered, and its wait is doubled all the same.
    state.evaluate(at(1_125_000), None, None);
    assert_eq!(state.current_schedule.reference.index(), place(1));
    assert_eq!(state.raise_after, Duration::from_micros(1_000_000));
    for (now, wait) in [(1_250_000, 2_000_000), (1_375_000, 4_000_000)] {
        state = RateControlState {
            raise_after: state.raise_after,
            raised: Last::At(at(now)),
            ..judged(Standing::Trial, 1, 60)
        };
        state.evaluate(at(now), None, None);
        assert_eq!(state.raise_after, Duration::from_micros(wait));
    }
    // Four seconds are the longest.
    state = RateControlState {
        raise_after: state.raise_after,
        raised: Last::At(at(1_500_000)),
        ..judged(Standing::Trial, 1, 60)
    };
    state.evaluate(at(1_500_000), None, None);
    assert_eq!(state.raise_after, Duration::from_micros(4_000_000));
    // Past the eighth of a second it goes back, and what it learnt is forgotten.
    state = RateControlState {
        raised: Last::At(at(1_500_000)),
        ..judged(Standing::Trial, 1, 60)
    };
    state.evaluate(at(1_625_001), None, None);
    assert_eq!(state.current_schedule.reference.index(), place(2));
    assert_eq!(state.lowered, Last::At(at(1_625_001)));
    assert_eq!(state.raise_after, RAISE_AFTER);
}

#[test]
fn a_trial_at_its_threshold_is_settled_and_a_settled_record_is_judged_at_every_fourth() {
    // Record 5 of HT is worth its place at 75 parts, and is good past 100.
    let mut trial = judged(Standing::Trial, 5, 80);
    trial.raise_after = Duration::from_micros(1_000_000);
    trial.evaluate(at(200_000), None, None);
    assert_eq!(trial.current_schedule.standing, Standing::Settled);
    assert_eq!(trial.raise_after, RAISE_AFTER);
    for (before, index) in [(0, 5), (1, 5), (2, 5), (3, 6)] {
        let mut settled = judged(Standing::Settled, 5, 60);
        settled.evaluations = before;
        settled.evaluate(at(200_000), None, None);
        assert_eq!(
            settled.current_schedule.reference.index(),
            place(index),
            "behind {before} evaluations"
        );
    }
}

#[test]
fn a_rate_nobody_evaluates_follows_the_aggregates() {
    let aggregates = |evaluated, index| {
        Some(Aggregates {
            evaluated: at(evaluated),
            schedule: crate::rate_schedule::record(RateScheduleKind::Dot11N, index),
        })
    };
    let fresh = || {
        let mut state = on(RateScheduleKind::Dot11N, 5);
        state.evaluated = Last::At(at(1_000_000));
        state
    };
    // Theirs an eighth of a second behind ours at the most: ours stands.
    for evaluated in [1_000_000, 1_124_999] {
        let mut state = fresh();
        state.evaluate(at(2_000_000), None, aggregates(evaluated, 2));
        assert_eq!(state, fresh());
    }
    // Later than that, or before ours, which the vendor's subtraction wraps.
    for evaluated in [1_125_000, 999_999] {
        let mut state = fresh();
        state.evaluate(at(2_000_000), None, aggregates(evaluated, 2));
        assert_eq!(state.current_schedule.reference.index(), place(2));
        assert_eq!(state.raised, Last::At(at(evaluated)));
        assert_eq!(state.evaluated, Last::At(at(evaluated)));
        // The same evaluation moves nothing again.
        let after = state;
        state.evaluate(at(2_000_001), None, aggregates(evaluated, 2));
        assert_eq!(state, after);
    }
    let mut state = fresh();
    state.evaluate(at(2_000_000), None, aggregates(1_500_000, 8));
    assert_eq!(state.lowered, Last::At(at(1_500_000)));
    assert_eq!(state.raised, Last::Never);
}

/// `TRC_PER_IS_GOOD`: past 100 parts and past two over the record's threshold,
/// each less the margin.
#[test]
fn a_share_is_good_past_a_hundred_and_past_the_record_s_threshold() {
    let good = |index, share, snr| {
        let record = crate::rate_schedule::record(RateScheduleKind::Dot11N, index);
        is_good(schedule_state(record), SuccessShare(share), snr)
    };
    // Record 8 is worth its place at 50, so a hundred alone counts.
    assert!(!good(8, 100, None));
    assert!(good(8, 101, None));
    // Record 1 at 114.
    assert!(!good(1, 116, None));
    assert!(good(1, 117, None));
    // MCS 7 needs 33 dB; ten more give back fifteen parts.
    assert!(!good(1, 101, Some(Snr::new(43))));
    assert!(good(1, 102, Some(Snr::new(43))));
}

/// The worst link does not keep a rate, nor raise it, by a signal that reads as a
/// great one.
#[test]
fn a_signal_below_the_noise_gives_no_share_back() {
    let record = schedule_state(crate::rate_schedule::record(RateScheduleKind::Dot11N, 5));
    let below = Some(Snr::new(-1));
    for share in 0..=128 {
        assert_eq!(
            is_good(record, SuccessShare(share), below),
            is_good(record, SuccessShare(share), None),
        );
    }
    // Worth its place at 75 parts, and held at 60 by the vendor.
    let mut trial = judged(Standing::Trial, 5, 60);
    trial.evaluate(at(200_000), below, None);
    assert_eq!(trial.current_schedule.reference.index(), place(6));
}
