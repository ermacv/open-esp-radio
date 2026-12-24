use super::*;

/// The octets a rate sends in each spacing, rounded up: by hand for HT20's
/// MCS 7 at the short guard interval (260 bits in 3.6 us) and for the widest
/// HE rate (1 960 subcarriers, 10 bits, 5/6, 8 streams, 13.6 us symbols),
/// then for every rate against the exact fraction.
#[test]
fn a_rate_s_minimum_subframe_is_what_it_sends_in_the_spacing_rounded_up() {
    use crate::ht::MinimumMpduStartSpacing as Spacing;
    let spacings = [
        (Spacing::NoRestriction, 0),
        (Spacing::Us0_25, 250),
        (Spacing::Us0_5, 500),
        (Spacing::Us1, 1_000),
        (Spacing::Us2, 2_000),
        (Spacing::Us4, 4_000),
        (Spacing::Us8, 8_000),
        (Spacing::Us16, 16_000),
    ];
    let minimum = |rate, spacing| match rate {
        PhyRate::Legacy(_) => None,
        PhyRate::Ht(rate) => Some(rate.minimum_subframe(spacing)),
        PhyRate::He(rate) => Some(rate.minimum_subframe(spacing)),
    };
    let mcs7 = ht(7, PpduBandwidth::Mhz20, crate::phy::HtGuardInterval::Short);
    assert_eq!(
        spacings.map(|(spacing, _)| minimum(mcs7, spacing).unwrap()),
        [0, 3, 5, 10, 19, 37, 73, 145]
    );
    let mut largest = 0;
    for rate in every_rate() {
        // Bits a symbol as a fraction, and the symbol's nanoseconds.
        let (bits, over, symbol) = match rate {
            PhyRate::Legacy(_) => continue,
            PhyRate::Ht(rate) => (
                u64::from(rate.parameters().2),
                1,
                if rate.short_gi() { 3_600 } else { 4_000 },
            ),
            PhyRate::He(rate) => {
                let (bits, over) = rate.data_bits_wide();
                (bits, over, 12_800 + rate.gi_ltf().guard_interval().get())
            }
        };
        for (spacing, nanos) in spacings {
            let exact = (bits * nanos).div_ceil(over * symbol * 8);
            assert_eq!(
                minimum(rate, spacing).map(u64::from),
                Some(exact),
                "{rate:?} {spacing:?}"
            );
            largest = largest.max(exact);
        }
    }
    assert_eq!(largest, 19_216);
}

#[test]
fn ht_rates_exist_only_at_20_and_40_mhz() {
    let mcs = HtMcs::new(7).unwrap();
    assert!(
        HtRate::new(
            mcs,
            PpduBandwidth::Mhz40,
            crate::phy::HtGuardInterval::Short
        )
        .is_some()
    );
    assert!(
        HtRate::new(
            mcs,
            PpduBandwidth::Mhz80,
            crate::phy::HtGuardInterval::Normal
        )
        .is_none()
    );
    assert_eq!(HtMcs::new(31).unwrap().spatial_streams().count(), 4);
    assert_eq!(HtMcs::new(32), None);
}

#[test]
fn he_dcm_is_limited_to_its_standard_mcs_and_streams() {
    let rate = |mcs, streams, dcm| {
        HeRate::new(
            HeMcs::new(mcs).unwrap(),
            SpatialStreams::new(streams).unwrap(),
            PpduBandwidth::Mhz20,
            HeGiLtf::Ltf2xGi800Ns,
            FecCoding::Bcc,
            dcm,
        )
    };
    for mcs in 0..=11 {
        assert!(rate(mcs, 1, crate::phy::Dcm::NotUsed).is_some());
        assert_eq!(
            rate(mcs, 1, crate::phy::Dcm::Used).is_some(),
            matches!(mcs, 0 | 1 | 3 | 4)
        );
    }
    assert!(rate(0, 2, crate::phy::Dcm::Used).is_some());
    assert!(rate(0, 3, crate::phy::Dcm::Used).is_none());
    assert_eq!(HeMcs::new(12), None);
    assert_eq!(SpatialStreams::new(0), None);
    assert_eq!(SpatialStreams::new(9), None);
}

#[test]
fn legacy_rates_report_their_modulation_and_rate() {
    assert!(!LegacyRate::Cck11M(DsssPreamble::Short).is_ofdm());
    assert!(LegacyRate::Ofdm6M.is_ofdm());
    assert_eq!(LegacyRate::Cck5M5(DsssPreamble::Long).kbps(), 5_500);
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Ofdm54M).bandwidth(),
        PpduBandwidth::Mhz20
    );
}

#[test]
fn nominal_rates_follow_the_standard_tables() {
    let ht = |mcs, bandwidth, guard_interval| {
        PhyRate::Ht(HtRate::new(HtMcs::new(mcs).unwrap(), bandwidth, guard_interval).unwrap())
    };
    assert_eq!(
        ht(0, PpduBandwidth::Mhz20, crate::phy::HtGuardInterval::Normal).nominal_kbps(),
        6_500
    );
    assert_eq!(
        ht(7, PpduBandwidth::Mhz20, crate::phy::HtGuardInterval::Short).nominal_kbps(),
        72_200
    );
    assert_eq!(
        ht(7, PpduBandwidth::Mhz40, crate::phy::HtGuardInterval::Normal).nominal_kbps(),
        135_000
    );
    assert_eq!(
        ht(15, PpduBandwidth::Mhz40, crate::phy::HtGuardInterval::Short).nominal_kbps(),
        300_000
    );

    let he = |mcs, gi_ltf, dcm| {
        PhyRate::He(
            HeRate::new(
                HeMcs::new(mcs).unwrap(),
                SpatialStreams::ONE,
                PpduBandwidth::Mhz20,
                gi_ltf,
                FecCoding::Bcc,
                dcm,
            )
            .unwrap(),
        )
    };
    // 117 bits per 13.6 µs symbol.
    assert_eq!(
        he(0, HeGiLtf::Ltf2xGi800Ns, crate::phy::Dcm::NotUsed).nominal_kbps(),
        8_602
    );
    assert_eq!(
        he(9, HeGiLtf::Ltf2xGi800Ns, crate::phy::Dcm::NotUsed).nominal_kbps(),
        114_705
    );
    assert_eq!(
        he(11, HeGiLtf::Ltf4xGi3200Ns, crate::phy::Dcm::NotUsed).nominal_kbps(),
        121_875
    );
    assert_eq!(
        he(1, HeGiLtf::Ltf2xGi1600Ns, crate::phy::Dcm::Used).nominal_kbps(),
        8_125
    );
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Cck5M5(DsssPreamble::Short)).nominal_kbps(),
        5_500
    );
}

#[test]
fn ppdu_durations_follow_the_txtime_of_each_format() {
    // ERP-OFDM: 20 us preamble, 4 us symbols of 24 bits at 6 Mb/s, and the
    // signal extension. A 32-octet BlockAck: (16 + 256 + 6) / 24 -> 12.
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Ofdm6M)
            .max_ppdu_duration(32)
            .map(Duration::as_micros)
            .unwrap(),
        20 + 48 + 6
    );
    // DSSS 1 Mb/s with the long preamble: 192 us and 8 us an octet.
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Dsss1M)
            .max_ppdu_duration(14)
            .map(Duration::as_micros)
            .unwrap(),
        192 + 112
    );
    // HT20 MCS 7, long GI, 1500 octets: 260 bits a symbol,
    // (16 + 12000 + 6) / 260 -> 47 symbols after the 36 us preamble.
    let ht = HtRate::new(
        HtMcs::new(7).unwrap(),
        PpduBandwidth::Mhz20,
        crate::phy::HtGuardInterval::Normal,
    )
    .unwrap();
    assert_eq!(
        PhyRate::Ht(ht)
            .max_ppdu_duration(1_500)
            .map(Duration::as_micros)
            .unwrap(),
        36 + 47 * 4 + 6
    );
    // The short GI keeps the symbols and shortens them to 3.6 us.
    let short = HtRate::new(
        HtMcs::new(7).unwrap(),
        PpduBandwidth::Mhz20,
        crate::phy::HtGuardInterval::Short,
    )
    .unwrap();
    assert_eq!(
        PhyRate::Ht(short)
            .max_ppdu_duration(1_500)
            .map(Duration::as_micros)
            .unwrap(),
        36 + 4 * 43 + 6
    );
    // HT40 doubles the bits a symbol.
    let ht40 = HtRate::new(
        HtMcs::new(7).unwrap(),
        PpduBandwidth::Mhz40,
        crate::phy::HtGuardInterval::Normal,
    )
    .unwrap();
    assert!(
        PhyRate::Ht(ht40)
            .max_ppdu_duration(1_500)
            .map(Duration::as_micros)
            .unwrap()
            < PhyRate::Ht(ht)
                .max_ppdu_duration(1_500)
                .map(Duration::as_micros)
                .unwrap()
    );
    // HE20 MCS 7, one stream, 2x LTF and 0.8 us GI: 234 * 6 * 5/6 = 1170
    // bits a 13.6 us symbol, (16 + 12000 + 6) / 1170 -> 11 symbols.
    let he = HeRate::new(
        HeMcs::new(7).unwrap(),
        SpatialStreams::new(1).unwrap(),
        PpduBandwidth::Mhz20,
        HeGiLtf::Ltf2xGi800Ns,
        FecCoding::Bcc,
        crate::phy::Dcm::NotUsed,
    )
    .unwrap();
    assert_eq!(
        PhyRate::He(he)
            .max_ppdu_duration(1_500)
            .map(Duration::as_micros)
            .unwrap(),
        (36_000_u64 + 7_200 + 11 * 13_600).div_ceil(1_000) + 16 + 6
    );
    // Longer PSDUs never take less time.
    for rate in [
        PhyRate::Ht(ht),
        PhyRate::He(he),
        PhyRate::Legacy(LegacyRate::Ofdm54M),
    ] {
        assert!(
            rate.max_ppdu_duration(3_000)
                .map(Duration::as_micros)
                .unwrap()
                >= rate
                    .max_ppdu_duration(1_500)
                    .map(Duration::as_micros)
                    .unwrap()
        );
    }
}

#[test]
fn unrepresentable_airtime_is_an_error_instead_of_a_truncated_duration() {
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Dsss1M)
            .max_ppdu_duration(u32::MAX)
            .map(Duration::as_micros),
        None
    );
    let rate = PhyRate::Legacy(LegacyRate::Dsss1M);
    let last = (u32::MAX - 192) / 8;
    assert!(
        rate.max_ppdu_duration(last)
            .map(Duration::as_micros)
            .is_some()
    );
    assert_eq!(
        rate.max_ppdu_duration(last + 1).map(Duration::as_micros),
        None
    );
}

#[test]
fn every_const_rate_and_symbol_fraction_matches_the_standard_formula() {
    // Independent arithmetic oracle for Tables 19-27/19-28, including the
    // tables' single-stream SGI rounding before multiplication by N_SS.
    let ht_rows = [
        (
            PpduBandwidth::Mhz20,
            [
                6_500, 13_000, 19_500, 26_000, 39_000, 52_000, 58_500, 65_000,
            ],
            [
                7_200, 14_400, 21_700, 28_900, 43_300, 57_800, 65_000, 72_200,
            ],
        ),
        (
            PpduBandwidth::Mhz40,
            [
                13_500, 27_000, 40_500, 54_000, 81_000, 108_000, 121_500, 135_000,
            ],
            [
                15_000, 30_000, 45_000, 60_000, 90_000, 120_000, 135_000, 150_000,
            ],
        ),
    ];
    for (bandwidth, long, short) in ht_rows {
        for index in 0..32 {
            for short_gi in [false, true] {
                let rate = HtRate::new(
                    HtMcs::new(index).unwrap(),
                    bandwidth,
                    if short_gi {
                        crate::phy::HtGuardInterval::Short
                    } else {
                        crate::phy::HtGuardInterval::Normal
                    },
                )
                .unwrap();
                let streams = u32::from(index / 8 + 1);
                let row = if short_gi { short } else { long };
                assert_eq!(rate.nominal_kbps(), row[usize::from(index % 8)] * streams);
                assert_eq!(
                    rate.parameters().2,
                    long[usize::from(index % 8)] * streams * 4 / 1_000
                );
            }
        }
    }

    // N_SD, N_BPSCS and coding fractions of 802.11ax-2021 27.5.1.
    let modulation = [
        (1, 1, 2),
        (2, 1, 2),
        (2, 3, 4),
        (4, 1, 2),
        (4, 3, 4),
        (6, 2, 3),
        (6, 3, 4),
        (6, 5, 6),
        (8, 3, 4),
        (8, 5, 6),
        (10, 3, 4),
        (10, 5, 6),
    ];
    for (bandwidth, subcarriers) in [
        (PpduBandwidth::Mhz20, 234_u64),
        (PpduBandwidth::Mhz40, 468),
        (PpduBandwidth::Mhz80, 980),
        (PpduBandwidth::Mhz160, 1_960),
    ] {
        for index in 0..12 {
            for streams in 1..=8 {
                for gi in [
                    HeGiLtf::Ltf1xGi800Ns,
                    HeGiLtf::Ltf2xGi800Ns,
                    HeGiLtf::Ltf2xGi1600Ns,
                    HeGiLtf::Ltf4xGi3200Ns,
                ] {
                    for dcm in [false, true] {
                        for fec in [FecCoding::Bcc, FecCoding::Ldpc] {
                            let rate = HeRate::new(
                                HeMcs::new(index).unwrap(),
                                SpatialStreams::new(streams).unwrap(),
                                bandwidth,
                                gi,
                                fec,
                                if dcm {
                                    crate::phy::Dcm::Used
                                } else {
                                    crate::phy::Dcm::NotUsed
                                },
                            );
                            if dcm && (!matches!(index, 0 | 1 | 3 | 4) || streams > 2) {
                                assert!(rate.is_none());
                                continue;
                            }
                            let rate = rate.unwrap();
                            let (bits, coding_numerator, coding_denominator) =
                                modulation[usize::from(index)];
                            let numerator =
                                subcarriers * bits * coding_numerator * u64::from(streams);
                            let denominator = coding_denominator * if dcm { 2 } else { 1 };
                            assert_eq!(rate.data_bits_wide(), (numerator, denominator));
                            assert_eq!(
                                u64::from(rate.nominal_kbps()),
                                numerator * 1_000_000
                                    / (denominator * (12_800 + gi.guard_interval().get()))
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn an_ht_mixed_ppdu_lasts_at_most_what_the_l_sig_length_carries() {
    assert_eq!(HT_MIXED_MAX_TXTIME.as_micros(), 5_484);
    let mcs7 = PhyRate::Ht(
        HtRate::new(
            HtMcs::new(7).unwrap(),
            PpduBandwidth::Mhz20,
            crate::phy::HtGuardInterval::Normal,
        )
        .unwrap(),
    );
    assert_eq!(mcs7.max_txtime().map(Duration::as_micros), Some(5_484));
    assert_eq!(
        PhyRate::Legacy(LegacyRate::Ofdm54M)
            .max_txtime()
            .map(Duration::as_micros),
        None
    );
    // 32 subframes of a full frame at MCS 7, 20 MHz, long GI pass it; 28 fit.
    let subframe = 1_552_u32;
    assert!(
        mcs7.max_ppdu_duration(32 * subframe)
            .map(Duration::as_micros)
            .unwrap()
            > 5_484
    );
    assert!(
        mcs7.max_ppdu_duration(28 * subframe)
            .map(Duration::as_micros)
            .unwrap()
            <= 5_484
    );
    assert!(
        mcs7.max_ppdu_duration(29 * subframe)
            .map(Duration::as_micros)
            .unwrap()
            > 5_484
    );
}

/// The L-SIG's LENGTH of an HE SU PPDU is 4 093 at most: one symbol more
/// asks 4 096, past its 12 bits.
#[test]
fn an_he_su_ppdu_lasts_at_most_what_the_l_sig_length_carries() {
    let longest = HE_SU_MAX_TXTIME.as_micros();
    let length = |micros: u64| (micros - 20).div_ceil(4) * 3 - 3 - 2;
    assert_eq!(length(longest), 4_093);
    assert_eq!(length(longest + 1), 4_096);
    let rate = |mcs| {
        PhyRate::He(
            HeRate::new(
                HeMcs::new(mcs).unwrap(),
                SpatialStreams::new(1).unwrap(),
                PpduBandwidth::Mhz20,
                HeGiLtf::Ltf2xGi800Ns,
                FecCoding::Ldpc,
                crate::phy::Dcm::NotUsed,
            )
            .unwrap(),
        )
    };
    assert_eq!(rate(0).max_txtime(), Some(HE_SU_MAX_TXTIME));
    // At MCS 0 a symbol of 13.6 us holds 117 bits: 5 800 octets are 397 of
    // them, 5 400 us beside the 58 of the preamble, the packet extension and
    // the signal extension; 5 850 are 401, 5 454.
    let lasts = |octets| {
        rate(0)
            .max_ppdu_duration(octets)
            .map(Duration::as_micros)
            .unwrap()
    };
    assert!(lasts(5_800) <= longest);
    assert!(lasts(5_850) > longest);
}

fn ht(mcs: u8, bandwidth: PpduBandwidth, guard_interval: crate::phy::HtGuardInterval) -> PhyRate {
    PhyRate::Ht(HtRate::new(HtMcs::new(mcs).unwrap(), bandwidth, guard_interval).unwrap())
}

#[test]
fn an_octet_is_sent_at_the_end_of_the_symbol_that_carries_it() {
    use PpduBandwidth::{Mhz20, Mhz40};
    // (rate, offset, ns): a 36-us HT-mixed preamble, then the symbols of
    // SERVICE and the PSDU through the octet, worked by hand.
    for (rate, offset, nanos) in [
        // HT20 MCS 0, 26 bits per 4-us symbol: 24, 144 and 272 bits.
        (ht(0, Mhz20, crate::phy::HtGuardInterval::Normal), 0, 40_000),
        (
            ht(0, Mhz20, crate::phy::HtGuardInterval::Normal),
            15,
            60_000,
        ),
        (
            ht(0, Mhz20, crate::phy::HtGuardInterval::Normal),
            31,
            80_000,
        ),
        // Its short GI: the same symbols of 3.6 us.
        (ht(0, Mhz20, crate::phy::HtGuardInterval::Short), 0, 39_600),
        (ht(0, Mhz20, crate::phy::HtGuardInterval::Short), 31, 75_600),
        // HT20 MCS 7, 260 bits: 1, 1 and 2 symbols.
        (ht(7, Mhz20, crate::phy::HtGuardInterval::Normal), 0, 40_000),
        (
            ht(7, Mhz20, crate::phy::HtGuardInterval::Normal),
            15,
            40_000,
        ),
        (
            ht(7, Mhz20, crate::phy::HtGuardInterval::Normal),
            31,
            44_000,
        ),
        // HT40 MCS 0, 54 bits: 1, 3 and 6 symbols.
        (ht(0, Mhz40, crate::phy::HtGuardInterval::Normal), 0, 40_000),
        (
            ht(0, Mhz40, crate::phy::HtGuardInterval::Normal),
            15,
            48_000,
        ),
        (ht(0, Mhz40, crate::phy::HtGuardInterval::Short), 31, 57_600),
        // HT40 MCS 7, 540 bits; 1500 octets end in symbol 23.
        (ht(7, Mhz40, crate::phy::HtGuardInterval::Normal), 0, 40_000),
        (
            ht(7, Mhz40, crate::phy::HtGuardInterval::Short),
            749,
            36_000 + 12 * 3_600,
        ),
        (
            ht(7, Mhz40, crate::phy::HtGuardInterval::Short),
            1_499,
            36_000 + 23 * 3_600,
        ),
        // Non-HT: 24 bits per 4-us symbol after 20 us; DSSS bit by bit after
        // the long preamble.
        (PhyRate::Legacy(LegacyRate::Ofdm6M), 0, 24_000),
        (PhyRate::Legacy(LegacyRate::Dsss1M), 0, 200_000),
    ] {
        assert_eq!(
            rate.psdu_octet_sent(offset).map(Nanoseconds::get),
            Some(nanos),
            "{rate:?} at {offset}"
        );
    }
}

#[test]
fn the_ppdu_ends_after_its_last_octet_by_tail_padding_and_signal_extension_only() {
    use PpduBandwidth::{Mhz20, Mhz40};
    for rate in [
        ht(0, Mhz20, crate::phy::HtGuardInterval::Normal),
        ht(0, Mhz20, crate::phy::HtGuardInterval::Short),
        ht(7, Mhz20, crate::phy::HtGuardInterval::Short),
        ht(0, Mhz40, crate::phy::HtGuardInterval::Normal),
        ht(7, Mhz40, crate::phy::HtGuardInterval::Short),
        ht(15, Mhz40, crate::phy::HtGuardInterval::Short),
        PhyRate::Legacy(LegacyRate::Ofdm54M),
    ] {
        for octets in [1_u32, 2, 33, 100, 1_554, 49_918] {
            let last = rate
                .psdu_octet_sent(octets - 1)
                .map(Nanoseconds::get)
                .unwrap();
            let end = rate
                .max_ppdu_duration(octets)
                .map(Duration::as_micros)
                .unwrap()
                * 1_000;
            // The signal extension, then at most one more symbol for the
            // tail bits and the short guard interval's 4-us rounding.
            assert!(last + 6_000 <= end, "{rate:?} {octets}: {last} {end}");
            assert!(
                end - 6_000 - last <= 8_000,
                "{rate:?} {octets}: {last} {end}"
            );
            // Each octet goes no earlier than the one before.
            assert!(rate.psdu_octet_sent(octets).map(Nanoseconds::get).unwrap() >= last);
        }
    }
}

#[test]
fn sixty_four_short_mpdus_land_after_the_preamble_and_a_lone_one_within_its_data() {
    // The first of 64 A-MPDU subframes of 44-octet MPDUs ends at octet 47
    // of the PSDU: in the first 3.6-us symbol after the 36-us preamble.
    let rate = ht(7, PpduBandwidth::Mhz40, crate::phy::HtGuardInterval::Short);
    assert_eq!(rate.psdu_octet_sent(47).map(Nanoseconds::get), Some(39_600));
    // One 32-octet MPDU without a delimiter at HT20 MCS 0: 272 bits, the
    // 11th symbol, 80 us; its PPDU ends 6 us of signal extension later.
    let lone = ht(0, PpduBandwidth::Mhz20, crate::phy::HtGuardInterval::Normal);
    assert_eq!(lone.psdu_octet_sent(31).map(Nanoseconds::get), Some(80_000));
    assert_eq!(
        lone.max_ppdu_duration(32).map(Duration::as_micros),
        Some(86)
    );
}

#[test]
fn an_offset_past_the_counting_range_is_refused() {
    let rate = ht(0, PpduBandwidth::Mhz20, crate::phy::HtGuardInterval::Normal);
    assert!(
        rate.psdu_octet_sent(u32::MAX)
            .map(Nanoseconds::get)
            .is_some()
    );
    let dsss = PhyRate::Legacy(LegacyRate::Dsss1M);
    assert!(
        dsss.psdu_octet_sent(u32::MAX)
            .map(Nanoseconds::get)
            .is_some()
    );
}

/// The rate's values as the table of every case gave them before they were
/// arithmetic over small tables: the reference, kept only here.
macro_rules! reference_he_rate_parameters {
    ($rate:expr, $value:ident) => {{
        macro_rules! streams {
            ($numerator:expr, $denominator:literal) => {
                match ($rate.spatial_streams.0, $rate.dcm) {
                    (1, false) => $value!($numerator * 1_u64, $denominator * 1_u64),
                    (1, true) => $value!($numerator * 1_u64, $denominator * 2_u64),
                    (2, false) => $value!($numerator * 2_u64, $denominator * 1_u64),
                    (2, true) => $value!($numerator * 2_u64, $denominator * 2_u64),
                    (3, false) => $value!($numerator * 3_u64, $denominator * 1_u64),
                    (3, true) => $value!($numerator * 3_u64, $denominator * 2_u64),
                    (4, false) => $value!($numerator * 4_u64, $denominator * 1_u64),
                    (4, true) => $value!($numerator * 4_u64, $denominator * 2_u64),
                    (5, false) => $value!($numerator * 5_u64, $denominator * 1_u64),
                    (5, true) => $value!($numerator * 5_u64, $denominator * 2_u64),
                    (6, false) => $value!($numerator * 6_u64, $denominator * 1_u64),
                    (6, true) => $value!($numerator * 6_u64, $denominator * 2_u64),
                    (7, false) => $value!($numerator * 7_u64, $denominator * 1_u64),
                    (7, true) => $value!($numerator * 7_u64, $denominator * 2_u64),
                    (_, false) => $value!($numerator * 8_u64, $denominator * 1_u64),
                    (_, true) => $value!($numerator * 8_u64, $denominator * 2_u64),
                }
            };
        }
        macro_rules! modulation {
            ($subcarriers:literal) => {
                match $rate.mcs.0 {
                    0 => streams!($subcarriers * 1_u64 * 1_u64, 2),
                    1 => streams!($subcarriers * 2_u64 * 1_u64, 2),
                    2 => streams!($subcarriers * 2_u64 * 3_u64, 4),
                    3 => streams!($subcarriers * 4_u64 * 1_u64, 2),
                    4 => streams!($subcarriers * 4_u64 * 3_u64, 4),
                    5 => streams!($subcarriers * 6_u64 * 2_u64, 3),
                    6 => streams!($subcarriers * 6_u64 * 3_u64, 4),
                    7 => streams!($subcarriers * 6_u64 * 5_u64, 6),
                    8 => streams!($subcarriers * 8_u64 * 3_u64, 4),
                    9 => streams!($subcarriers * 8_u64 * 5_u64, 6),
                    10 => streams!($subcarriers * 10_u64 * 3_u64, 4),
                    _ => streams!($subcarriers * 10_u64 * 5_u64, 6),
                }
            };
        }
        match $rate.bandwidth {
            PpduBandwidth::Mhz20 => modulation!(234_u64),
            PpduBandwidth::Mhz40 => modulation!(468_u64),
            PpduBandwidth::Mhz80 => modulation!(980_u64),
            PpduBandwidth::Mhz160 => modulation!(1_960_u64),
        }
    }};
}

fn reference_kbps(rate: HeRate) -> u32 {
    macro_rules! kbps {
        ($numerator:expr, $denominator:expr) => {{
            let symbol = match rate.gi_ltf {
                HeGiLtf::Ltf1xGi800Ns | HeGiLtf::Ltf2xGi800Ns => 13_600,
                HeGiLtf::Ltf2xGi1600Ns => 14_400,
                HeGiLtf::Ltf4xGi3200Ns => 16_000,
            };
            ($numerator * 1_000_000 / ($denominator * symbol)) as u32
        }};
    }
    reference_he_rate_parameters!(rate, kbps)
}

fn reference_fraction(rate: HeRate) -> (u64, u64) {
    macro_rules! fraction {
        ($numerator:expr, $denominator:expr) => {
            ($numerator, $denominator)
        };
    }
    reference_he_rate_parameters!(rate, fraction)
}

/// Every HE rate `HeRate::new` admits keeps its nominal rate and its exact
/// N_DBPS fraction.
#[test]
fn every_he_rate_keeps_its_nominal_rate_and_its_data_bits_per_symbol() {
    let mut rates = 0;
    for mcs in 0..=11 {
        for streams in 1..=8 {
            for bandwidth in [
                PpduBandwidth::Mhz20,
                PpduBandwidth::Mhz40,
                PpduBandwidth::Mhz80,
                PpduBandwidth::Mhz160,
            ] {
                for gi_ltf in [
                    HeGiLtf::Ltf1xGi800Ns,
                    HeGiLtf::Ltf2xGi800Ns,
                    HeGiLtf::Ltf2xGi1600Ns,
                    HeGiLtf::Ltf4xGi3200Ns,
                ] {
                    for fec in [FecCoding::Bcc, FecCoding::Ldpc] {
                        for dcm in [Dcm::NotUsed, Dcm::Used] {
                            let Some(rate) = HeRate::new(
                                HeMcs::new(mcs).unwrap(),
                                SpatialStreams::new(streams).unwrap(),
                                bandwidth,
                                gi_ltf,
                                fec,
                                dcm,
                            ) else {
                                continue;
                            };
                            rates += 1;
                            assert_eq!(rate.nominal_kbps(), reference_kbps(rate), "{rate:?}");
                            assert_eq!(rate.data_bits_wide(), reference_fraction(rate), "{rate:?}");
                        }
                    }
                }
            }
        }
    }
    assert_eq!(rates, 12 * 8 * 4 * 4 * 2 + 4 * 2 * 4 * 4 * 2);
}

/// Every rate a PPDU goes at: DSSS, CCK and OFDM, HT and HE SU.
fn every_rate() -> std::vec::Vec<PhyRate> {
    let mut rates: std::vec::Vec<_> = [
        LegacyRate::Dsss1M,
        LegacyRate::Dsss2M(DsssPreamble::Long),
        LegacyRate::Dsss2M(DsssPreamble::Short),
        LegacyRate::Cck5M5(DsssPreamble::Long),
        LegacyRate::Cck5M5(DsssPreamble::Short),
        LegacyRate::Cck11M(DsssPreamble::Long),
        LegacyRate::Cck11M(DsssPreamble::Short),
        LegacyRate::Ofdm6M,
        LegacyRate::Ofdm9M,
        LegacyRate::Ofdm12M,
        LegacyRate::Ofdm18M,
        LegacyRate::Ofdm24M,
        LegacyRate::Ofdm36M,
        LegacyRate::Ofdm48M,
        LegacyRate::Ofdm54M,
    ]
    .into_iter()
    .map(PhyRate::Legacy)
    .collect();
    for mcs in 0..=31 {
        for bandwidth in [PpduBandwidth::Mhz20, PpduBandwidth::Mhz40] {
            for guard in [
                crate::phy::HtGuardInterval::Normal,
                crate::phy::HtGuardInterval::Short,
            ] {
                rates.push(ht(mcs, bandwidth, guard));
            }
        }
    }
    for mcs in 0..=11 {
        for streams in 1..=8 {
            for bandwidth in [
                PpduBandwidth::Mhz20,
                PpduBandwidth::Mhz40,
                PpduBandwidth::Mhz80,
                PpduBandwidth::Mhz160,
            ] {
                for gi_ltf in [
                    HeGiLtf::Ltf1xGi800Ns,
                    HeGiLtf::Ltf2xGi800Ns,
                    HeGiLtf::Ltf2xGi1600Ns,
                    HeGiLtf::Ltf4xGi3200Ns,
                ] {
                    for dcm in [Dcm::NotUsed, Dcm::Used] {
                        rates.extend(
                            HeRate::new(
                                HeMcs::new(mcs).unwrap(),
                                SpatialStreams::new(streams).unwrap(),
                                bandwidth,
                                gi_ltf,
                                FecCoding::Bcc,
                                dcm,
                            )
                            .map(PhyRate::He),
                        );
                    }
                }
            }
        }
    }
    rates
}

/// At every rate, and for limits from below a preamble to the longest HT
/// PPDU, the longest PSDU within a limit fits it and one octet more does
/// not; a limit no PSDU fits has none.
#[test]
fn the_longest_psdu_within_a_limit_fits_it_and_one_octet_more_does_not() {
    for rate in every_rate() {
        for micros in (0..60).chain((60..5_600).step_by(37)).chain([5_484, 5_485]) {
            let limit = Duration::from_micros(micros);
            let fits = |octets| rate.max_ppdu_duration(octets).unwrap() <= limit;
            match rate.max_psdu_within(limit) {
                Some(octets) => assert!(
                    fits(octets) && !fits(octets + 1),
                    "{rate:?} within {micros} us: {octets} octets"
                ),
                None => assert!(!fits(0), "{rate:?} within {micros} us"),
            }
        }
    }
}

/// What fits a time at 20 MHz fits it at the rate's own width: the narrow PPDU is never the
/// shorter one, whatever the encoders and the preambles add.
#[test]
fn what_fits_a_time_at_20_mhz_fits_it_at_every_width() {
    for rate in every_rate() {
        let narrow = rate.at_20_mhz();
        assert_eq!(narrow.bandwidth(), PpduBandwidth::Mhz20);
        assert_eq!(narrow.at_20_mhz(), narrow);
        if rate.bandwidth() == PpduBandwidth::Mhz20 {
            assert_eq!(narrow, rate);
        }
        for micros in (0..5_600).step_by(37).chain([5_484]) {
            let limit = Duration::from_micros(micros);
            assert!(
                narrow.max_psdu_within(limit) <= rate.max_psdu_within(limit),
                "{rate:?} within {micros} us"
            );
        }
    }
}

/// A length past a `u32` is answered as the largest one.
#[test]
fn a_limit_no_psdu_reaches_answers_the_largest_length() {
    let fast = ht(31, PpduBandwidth::Mhz40, crate::phy::HtGuardInterval::Short);
    assert_eq!(
        fast.max_psdu_within(Duration::from_micros(u64::from(u32::MAX))),
        Some(u32::MAX)
    );
}
