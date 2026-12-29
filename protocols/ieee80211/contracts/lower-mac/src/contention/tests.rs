use super::*;

/// The capabilities record of a backend of these tests.
const CAPS: crate::LowerMacCapabilities = crate::LowerMacCapabilities {
    bands: crate::Band::Ghz2_4.set(),
    formats: crate::FormatWidths {
        non_ht: crate::Width::Mhz20.set(),
        ht: crate::Width::Mhz20.set(),
        he: crate::Width::Mhz20.set(),
    },
    rates: crate::RateSupport {
        dsss_cck: crate::Support::Supported,
        ofdm: crate::Support::Supported,
        ht_max_mcs: oer_protocols_ieee80211_wire::phy::HtMcs::new(7),
        ht_short_guard: crate::Width::Mhz20.set(),
        he_max_mcs: oer_protocols_ieee80211_wire::phy::HeMcs::new(9),

        he_dcm: crate::Support::Unsupported,
        he_ldpc: crate::Support::Unsupported,
        spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    },
    ampdu: crate::AmpduCapabilities::NONE,
    max_mpdu_length: crate::MpduOctets::constant::<2304>(),
    station_receive_filters: crate::ReceiveRule::BSS_MEMBER,
    access_point_receive_filters: crate::ReceiveRule::BSS_MEMBER,
    rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
    rx_block_ack_max_window: Some(
        oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
    ),
    rx_amsdu_in_ampdu: true,
    edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
    edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
    edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
};

/// A backend of these tests: the field of its backoff is ten bits wide.
struct Backend;
impl crate::Ieee80211Capabilities for Backend {
    const CAPS: crate::LowerMacCapabilities = CAPS;
}

fn standard() -> SupportedEdca<Backend> {
    SupportedEdca::new(crate::EdcaParameterSet::WMM_DEFAULT)
        .expect("the standard's defaults fit the backend")
}

#[test]
fn a_success_draws_from_ecw_min_and_each_failure_doubles_up_to_ecw_max() {
    // AC_BE of the standard's defaults: ECWmin 4, ECWmax 10.
    let set = standard();
    let best_effort = WmmAccessCategory::BestEffort;
    let mut exponent = set.least(best_effort);
    assert_eq!(exponent.get().get(), 4);
    let mut seen = [0_u8; 8];
    for slot in &mut seen {
        exponent = set.widened(best_effort, exponent);
        *slot = exponent.get().get();
    }
    assert_eq!(seen, [5, 6, 7, 8, 9, 10, 10, 10]);
    assert_eq!(set.least(best_effort).get().get(), 4);
}

#[test]
fn a_draw_takes_the_low_bits_of_its_window() {
    let set = standard();
    let best_effort = WmmAccessCategory::BestEffort;
    let least = set.least(best_effort);
    for (word, slots) in [
        (0, 0),
        (0xffff_ffff, 15),
        (0x1234_5678, 8),
        (0x0000_0010, 0),
    ] {
        assert_eq!(
            Backoff::draw(least, BackoffDraw(word)).get(),
            slots,
            "{word:#x}"
        );
    }
    let mut widest = least;
    for _ in 0..8 {
        widest = set.widened(best_effort, widest);
    }
    assert_eq!(Backoff::draw(widest, BackoffDraw(u32::MAX)).get(), 1023);
    let field = Backoff::draw(widest, BackoffDraw(u32::MAX)).field::<10>();
    assert_eq!(field.get(), 1023);
}

#[test]
fn a_contention_carries_the_categorys_aifsn_with_its_draw() {
    let set = standard();
    let voice = WmmAccessCategory::Voice;
    let wmm = set.get().access_category(voice).wmm;
    let contention = set.contention(voice, set.least(voice), BackoffDraw(0xffff_ffff));
    assert_eq!(contention.aifsn, wmm.aifsn);
    // AC_VO: ECWmin 2, so the window is 0..=3.
    assert_eq!(contention.backoff.get(), 3);
}

#[test]
fn an_exponent_of_another_set_is_held_inside_the_new_bounds() {
    let set = standard();
    let best_effort = WmmAccessCategory::BestEffort;
    let voice = WmmAccessCategory::Voice;
    // AC_BE reaches 10; AC_VO's bounds are 2..=3.
    let mut wide = set.least(best_effort);
    for _ in 0..8 {
        wide = set.widened(best_effort, wide);
    }
    assert_eq!(set.within(voice, wide).get().get(), 3);
    assert_eq!(set.within(best_effort, set.least(voice)).get().get(), 4);
    let middle = set.widened(best_effort, set.least(best_effort));
    assert_eq!(set.within(best_effort, middle), middle);
}

#[test]
fn a_remaining_lifetime_is_rounded_up_to_a_whole_time_unit_and_is_at_least_one() {
    let set = standard();
    let voice = WmmAccessCategory::Voice;
    let micros = oer_portable_time_values::Duration::from_micros;
    // The standard lifetime, 500 TU, of an MSDU just admitted.
    assert_eq!(set.remaining(voice, micros(0)).time_units().get(), 500);
    // One microsecond less is still the 500th TU begun.
    assert_eq!(set.remaining(voice, micros(1)).time_units().get(), 500);
    assert_eq!(set.remaining(voice, micros(1024)).time_units().get(), 499);
    assert_eq!(set.remaining(voice, micros(1025)).time_units().get(), 499);
    assert_eq!(set.remaining(voice, micros(2049)).time_units().get(), 498);
    // Less than one TU left, none left and past it: one TU.
    assert_eq!(
        set.remaining(voice, micros(499 * 1024 + 1))
            .time_units()
            .get(),
        1
    );
    assert_eq!(
        set.remaining(voice, micros(500 * 1024)).time_units().get(),
        1
    );
    assert_eq!(
        set.remaining(voice, micros(10_000_000)).time_units().get(),
        1
    );
}

#[test]
fn the_later_of_two_remaining_lifetimes_is_the_larger() {
    let set = standard();
    let voice = WmmAccessCategory::Voice;
    let micros = oer_portable_time_values::Duration::from_micros;
    let older = set.remaining(voice, micros(300 * 1024));
    let newer = set.remaining(voice, micros(100 * 1024));
    assert_eq!(older.max(newer), newer);
    assert_eq!(newer.max(older), newer);
}

/// The standard's default set with Best Effort's exponents.
fn received(
    ecw_min: oer_portable_values_bounded::bits::U8<4>,
    ecw_max: oer_portable_values_bounded::bits::U8<4>,
) -> oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet {
    use oer_protocols_ieee80211_wire::extensions::wmm::{WmmAcParameters, WmmParameterSet};
    let standard = WmmParameterSet::WMM_DEFAULT;
    WmmParameterSet::new(
        oer_portable_values_bounded::bits::U8::constant::<7>(),
        oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::Supported,
        [
            WmmAcParameters {
                ecw_min,
                ecw_max,
                ..standard.access_category(WmmAccessCategory::BestEffort)
            },
            standard.access_category(WmmAccessCategory::Background),
            standard.access_category(WmmAccessCategory::Video),
            standard.access_category(WmmAccessCategory::Voice),
        ],
    )
}

/// A set from the air is limited to the backend's largest exponent, all
/// else as received; our own set past it does not build.
#[test]
fn a_received_window_past_the_backends_is_taken_as_the_largest() {
    let four_bits = |value| oer_portable_values_bounded::bits::U8::<4>::new(value).unwrap();
    for (min, max, held_min, held_max) in [
        (4, 10, 4, 10),
        (4, 15, 4, 10),
        (11, 15, 10, 10),
        (10, 11, 10, 10),
    ] {
        let set = SupportedEdca::<Backend>::received(received(four_bits(min), four_bits(max)));
        assert_eq!(
            set.unwrap().get().wmm(),
            received(four_bits(held_min), four_bits(held_max)),
            "ECWmin {min}, ECWmax {max}"
        );
    }
    let ours = crate::EdcaParameterSet::from_wmm(received(four_bits(4), four_bits(15)));
    assert_eq!(SupportedEdca::<Backend>::new(ours), None);
}

/// An AIFSN below two is air input, not a set to refuse: it is taken as two
/// in the category that carries it, all else as received.
#[test]
fn a_received_aifsn_below_two_is_taken_as_two() {
    let four_bits = |value| oer_portable_values_bounded::bits::U8::<4>::new(value).unwrap();
    let standard = received(four_bits(4), four_bits(10));
    let with = |category: WmmAccessCategory, aifsn| {
        let mut records = [
            standard.access_category(WmmAccessCategory::BestEffort),
            standard.access_category(WmmAccessCategory::Background),
            standard.access_category(WmmAccessCategory::Video),
            standard.access_category(WmmAccessCategory::Voice),
        ];
        category.select_mut(&mut records).aifsn = four_bits(aifsn);
        oer_protocols_ieee80211_wire::extensions::wmm::WmmParameterSet::new(
            standard.parameter_set_count,
            standard.uapsd,
            records,
        )
    };
    for category in WmmAccessCategory::ALL {
        for (aifsn, held) in [(0, 2), (1, 2), (2, 2), (3, 3)] {
            let set = SupportedEdca::<Backend>::received(with(category, aifsn));
            assert_eq!(
                set.unwrap().get().wmm(),
                with(category, held),
                "{category:?}, AIFSN {aifsn}"
            );
        }
    }
}

/// An ECWmin above its ECWmax is refused as received: the limit would make
/// (15, 12) a set of equal exponents.
#[test]
fn a_received_set_that_contradicts_itself_is_refused() {
    let four_bits = |value| oer_portable_values_bounded::bits::U8::<4>::new(value).unwrap();
    for (min, max) in [(4, 3), (15, 12), (11, 10)] {
        let set = received(four_bits(min), four_bits(max));
        assert_eq!(
            SupportedEdca::<Backend>::received(set),
            None,
            "{min}, {max}"
        );
    }
}

/// Behind a chain without an answer a draw counts from its start, also in another set's bounds, and behind a
/// success from the idle medium again.
#[test]
fn a_draw_counts_from_its_start_behind_a_failure_alone() {
    let set = standard();
    let best_effort = WmmAccessCategory::BestEffort;
    let counts = |window| set.contention(best_effort, window, BackoffDraw(0)).counts;
    let least = set.least(best_effort);
    assert_eq!(counts(least), CountsFrom::Idle);
    let failed = set.widened(best_effort, least);
    assert_eq!(counts(failed), CountsFrom::Start);
    let held = set.within(WmmAccessCategory::Voice, failed);
    assert_eq!(counts(held), CountsFrom::Start);
    let given_up = set.given_up(best_effort);
    assert_eq!(given_up.get(), least.get());
    assert_eq!(counts(given_up), CountsFrom::Start);
}
