//! The TX DC search by the power detector over the models, against the
//! vendor's order written out on a journal of its own, each measured code
//! written out; the outcomes and the records against the vendor's.

use super::*;
use crate::analog::pbus::{ForceTest, PbusPoint};
use crate::record::ExhaustedWait;
use crate::tx::dc_power_detector::{
    PhyTxDcPwdetMode, PhyTxDcPwdetOutcome, PhyTxDcPwdetSearchOutcome, PhyTxDcPwdetSearchRequest,
};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use core::ops::RangeInclusive;
use oer_chips_esp32s31_hal::radio::phy::pbus::model::Pbus;
use std::vec::Vec;

const INITIAL: [u16; 4] = [0x100; 4];
const BLUETOOTH: PhyTxDcPwdetMode = PhyTxDcPwdetMode::Bluetooth;

/// TX off: `phy_txdc_cal_pwdet_init`'s first five force tests, and its
/// take-down's last five.
const TX_OFF: [(Selector, PbusPath, u16); 5] = [
    (RftxA, First, 0),
    (RftxB, First, 0),
    (Bb, First, 0),
    (Bb, Second, 0),
    (Rfrx, First, 0),
];

/// RX off, after TX off.
const RX_OFF: [(Selector, PbusPath, u16); 3] = [(Rfrx, First, 0), (Bb, First, 0), (Bb, Second, 0)];

/// TX on, after the wide tone.
const TX_ON: [(Selector, PbusPath, u16); 11] = [
    (Rfrx, First, 0x80),
    (Rfrx, Second, 0),
    (RftxA, Second, 0),
    (Bb, First, 0x7c),
    (DcoA, First, 0x100),
    (DcoB, First, 0x100),
    (DcoA, Second, 0x100),
    (DcoB, Second, 0x100),
    (Bb, Second, 0),
    (RftxA, First, 0x0b),
    (RftxB, First, 0x1cf),
];

/// The codes one component measures: its prechecks, then its scan up
/// through `up` and down from the top of `down` to its bottom.
fn scan(prechecks: &[u16], up: RangeInclusive<u16>, down: RangeInclusive<u16>) -> Vec<u16> {
    let mut codes = prechecks.to_vec();
    codes.extend(up);
    codes.extend(down.rev());
    codes
}

/// The codes of a component whose power is flat about `base`: one
/// precheck, then fifty points each way from ten off.
fn flat(base: u16) -> Vec<u16> {
    scan(
        &[base + 10, base - 10],
        base + 10..=base + 59,
        base - 59..=base - 10,
    )
}

/// The vendor's force tests of `forces` in order, ending at the first that
/// runs out: whether all ended.
fn forced<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
) -> bool {
    forces.iter().all(|&(selector, path, value)| {
        vendor_force(counter, hardware, selector, path, value).is_ok()
    })
}

/// The vendor's four DCO force tests of `word`.
fn forced_word<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    [a_first, b_first, a_second, b_second]: [u16; 4],
) -> bool {
    forced(
        counter,
        hardware,
        &[
            (DcoA, First, a_first),
            (DcoB, First, b_first),
            (DcoA, Second, a_second),
            (DcoB, Second, b_second),
        ],
    )
}

/// `phy_txdc_cal_pwdet_new` as its measured codes say: each measurement
/// the word's four force tests, 10 µs and two tone conversions with the
/// arm cleared; the first component's codes over `initial`, the second's
/// over the first's `found`, then the found word forced. Whether it ended.
///
/// SOURCE: rev0 ROM `phy_txdc_cal_pwdet_new`.
fn vendor_search<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    initial: [u16; 4],
    codes: &[Vec<u16>; 2],
    found: [u16; 2],
) -> bool {
    let mut word = initial;
    for (component, codes) in codes.iter().enumerate() {
        let place = 2 + component;
        for &code in codes {
            if let Some(slot) = word.get_mut(place) {
                *slot = code;
            }
            if !forced_word(counter, hardware, word) {
                return false;
            }
            settle(counter, 10);
            for _ in 0..2 {
                if vendor_conversion(counter, hardware, crate::tx::sar::ReadyPoll::Tone, false)
                    .is_none()
                {
                    counter.ran_out();
                    return false;
                }
            }
        }
        if let (Some(slot), Some(&code)) = (word.get_mut(place), found.get(component)) {
            *slot = code;
        }
    }
    forced_word(counter, hardware, word)
}

/// The search from `INITIAL` over `make` against the vendor's measuring
/// `codes`: its result and its record.
fn searched(
    make: impl Fn() -> Devices,
    codes: [Vec<u16>; 2],
    found: [u16; 2],
) -> (Result<PhyTxDcPwdetSearchOutcome, PhyFault>, PhyRecord, u16) {
    let ran_out = core::cell::Cell::new(0);
    let (result, record) = same(
        make,
        |counter, hardware, record| {
            crate::tx::dc_power_detector::tx_dc_pwdet_search::<RomShortDelay, _, _>(
                counter,
                hardware,
                PhyTxDcPwdetSearchRequest {
                    identity: 1,
                    initial: INITIAL,
                },
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetectorSearch,
            )
        },
        |counter, hardware| {
            let _ended = vendor_search(counter, hardware, INITIAL, &codes, found);
            ran_out.set(counter.waits_run_out());
        },
    );
    (result, record, ran_out.get())
}

/// The models, each conversion the power `power` gives the codes forced at
/// the second paths of DCO A and DCO B.
fn powered(power: fn([u16; 2]) -> u16) -> Devices {
    sampled(Conversion::After(0), Samples::OfDcos(power), IDLE)
}

/// The search's outcome of `dco` after `measurements`.
const fn outcome(dco: [u16; 4], measurements: u8) -> PhyTxDcPwdetSearchOutcome {
    PhyTxDcPwdetSearchOutcome {
        identity: 1,
        dco,
        measurements,
    }
}

/// A conversion's result of a power whose minimum lies at the codes 0x108
/// and 0xf9: four a code away from each.
fn valley([a, b]: [u16; 2]) -> u16 {
    100 + 4 * a.abs_diff(0x108) + 4 * b.abs_diff(0xf9)
}

/// `phy_txdc_cal_pwdet_new` over a valley: for each component, the
/// prechecks at ten above and below narrow the side whose power is lower
/// than the other's by more than 15, by five a time, twice at most; the
/// scan goes up from the upper step until, from its seventh point on, a
/// power lies 30 above the least, then down the same way; the component's
/// result is the middle of the codes near the least. The second moves
/// over the first's result, and the found word is forced last.
#[test]
fn the_search_finds_each_component_s_least_power_in_turn() {
    let result = searched(
        || powered(valley),
        [
            // Below lies higher: its step 10, 5, then 0; up from 0x10a to
            // 0x112, down from 0x100 to 0xf8.
            scan(&[0x10a, 0xf6, 0x10a, 0xfb], 0x10a..=0x112, 0xf8..=0x100),
            // Above lies higher: up from 0x100 to 0x108, down from 0xf6 to
            // 0xee.
            scan(&[0x10a, 0xf6, 0x105, 0xf6], 0x100..=0x108, 0xee..=0xf6),
        ],
        [0x108, 0xf9],
    );
    assert_eq!(
        result,
        (
            Ok(outcome([0x100, 0x100, 0x108, 0xf9], 44)),
            PhyRecord::Clean,
            0
        )
    );
}

/// A flat power: the first precheck ends the prechecks, each scan runs its
/// fifty points, and the middle is the initial code.
#[test]
fn a_flat_power_scans_fifty_points_each_way_and_keeps_the_initial_word() {
    assert_eq!(
        searched(|| powered(|_| 100), [flat(0x100), flat(0x100)], [0x100; 2]),
        (Ok(outcome(INITIAL, 204)), PhyRecord::Clean, 0)
    );
}

/// A precheck narrows a step only past 15: a power 15 above on the upper
/// side of the first component, or on the lower side of the second, ends
/// the prechecks at their first, as a flat power does.
#[test]
fn a_precheck_difference_of_fifteen_narrows_no_step() {
    assert_eq!(
        searched(
            || powered(|[a, b]| 100 + 15 * u16::from(a == 0x10a) + 15 * u16::from(b == 0xf6)),
            [flat(0x100), flat(0x100)],
            [0x100; 2],
        ),
        (Ok(outcome(INITIAL, 204)), PhyRecord::Clean, 0)
    );
}

/// A precheck difference of 16 narrows its side's step: above on the
/// upper side of the first component, or on the lower side of the second,
/// a second precheck follows at the step of five, and the scan of that
/// side starts five off.
#[test]
fn a_precheck_difference_of_sixteen_narrows_its_side() {
    assert_eq!(
        searched(
            || powered(|[a, _]| 100 + 16 * u16::from(a == 0x10a)),
            [
                scan(&[0x10a, 0xf6, 0x105, 0xf6], 0x105..=0x136, 0xc5..=0xf6),
                flat(0x100),
            ],
            [0xfe, 0x100],
        ),
        (
            Ok(outcome([0x100, 0x100, 0xfe, 0x100], 206)),
            PhyRecord::Clean,
            0
        )
    );
    assert_eq!(
        searched(
            || powered(|[_, b]| 100 + 16 * u16::from(b == 0xf6)),
            [
                flat(0x100),
                scan(&[0x10a, 0xf6, 0x10a, 0xfb], 0x10a..=0x13b, 0xca..=0xfb),
            ],
            [0x100, 0x103],
        ),
        (
            Ok(outcome([0x100, 0x100, 0x100, 0x103], 206)),
            PhyRecord::Clean,
            0
        )
    );
}

/// A scan ends at a power more than 30 above its least, from its seventh
/// point on; 30 above goes on. The boundary is the upward scan's last
/// point, its result the middle of the codes within 20 of the least.
#[test]
fn a_scan_ends_past_thirty_above_its_least_and_its_upward_end_is_the_boundary() {
    // Up from 0x10a: six at the least, then 30 above, then 31; down from
    // 0xf6: three at the least, three 25 above, then 31.
    let result = searched(
        || {
            powered(|[a, _]| match a {
                0x110 => 130,
                0x111 | 0xf0 => 131,
                0xf1..=0xf3 => 125,
                _ => 100,
            })
        },
        [
            scan(&[0x10a, 0xf6], 0x10a..=0x111, 0xf0..=0xf6),
            flat(0x100),
        ],
        [0x102, 0x100],
    );
    // The first: eight up, seven down; the codes within the band reach
    // 0x10f up and 0xf4 down, their middle 0x102. The second is flat.
    assert_eq!(
        result,
        (
            Ok(outcome([0x100, 0x100, 0x102, 0x100], 2 + 8 + 7 + 2 + 100)),
            PhyRecord::Clean,
            0
        )
    );
}

/// A scan ends no earlier than its seventh point: a power more than 30
/// above the least at the sixth goes on.
#[test]
fn a_scan_goes_on_to_its_seventh_point() {
    // Up from 0x10a: 31 above at 0x10f, the sixth, and at 0x111, the
    // eighth; the scan down is flat.
    let result = searched(
        || powered(|[a, _]| if a == 0x10f || a == 0x111 { 131 } else { 100 }),
        [
            scan(&[0x10a, 0xf6], 0x10a..=0x111, 0xc5..=0xf6),
            flat(0x100),
        ],
        [0xea, 0x100],
    );
    assert_eq!(
        result,
        (
            Ok(outcome([0x100, 0x100, 0xea, 0x100], 2 + 8 + 50 + 102)),
            PhyRecord::Clean,
            0
        )
    );
}

/// The band reaches 20 above the least when the scans' first points
/// differ by less: a power 20 above lies within it, 21 above outside.
#[test]
fn the_band_reaches_twenty_above_the_least() {
    // As the scan's end above, with the three points before the downward
    // end at `above` over the least.
    let scanned = |power: fn([u16; 2]) -> u16, found| {
        searched(
            || powered(power),
            [
                scan(&[0x10a, 0xf6], 0x10a..=0x111, 0xf0..=0xf6),
                flat(0x100),
            ],
            [found, 0x100],
        )
        .0
        .map(|outcome| outcome.dco)
    };
    let within = |[a, _]: [u16; 2]| match a {
        0x110 => 130,
        0x111 | 0xf0 => 131,
        0xf1..=0xf3 => 120,
        _ => 100,
    };
    let outside = |[a, _]: [u16; 2]| match a {
        0x110 => 130,
        0x111 | 0xf0 => 131,
        0xf1..=0xf3 => 121,
        _ => 100,
    };
    // Within, the codes reach 0xf1 down, their middle 0x100; outside,
    // 0xf4, their middle 0x102.
    assert_eq!(scanned(within, 0x100), Ok([0x100, 0x100, 0x100, 0x100]));
    assert_eq!(scanned(outside, 0x102), Ok([0x100, 0x100, 0x102, 0x100]));
}

/// The band is the scans' first points' difference where that is more
/// than 20: first points 40 apart let in what lies up to 40 above the
/// least, where a band of 20 would let in the least alone.
#[test]
fn the_band_is_the_first_points_difference_past_twenty() {
    // The prechecks narrow the upper step twice (171 above 100 at 0x10a,
    // then at 0x105): up from 0x100 at 140, 40 above the least, to 0x106,
    // 31 above it; down from 0xf6 at 100, then 30 above to 0xf1 and 31
    // above at 0xf0, the seventh. Within 40 the codes reach 0x100 up and
    // 0xf0 down, their middle 0xf8; within 20, 0xf6 alone, its middle
    // with the upper step 0xfb.
    let result = searched(
        || {
            powered(|[a, _]| match a {
                0x100 => 140,
                0x101..=u16::MAX => 171,
                0xf1..=0xf5 => 130,
                0xf0 => 131,
                _ => 100,
            })
        },
        [
            scan(&[0x10a, 0xf6, 0x105, 0xf6], 0x100..=0x106, 0xf0..=0xf6),
            flat(0x100),
        ],
        [0xf8, 0x100],
    );
    assert_eq!(
        result,
        (
            Ok(outcome([0x100, 0x100, 0xf8, 0x100], 4 + 7 + 7 + 102)),
            PhyRecord::Clean,
            0
        )
    );
}

/// A fault ends the search where it happened: a conversion never ready
/// at the first measurement, or a force test that runs out at the first
/// measurement's first, fourth, or the second's first.
#[test]
fn a_fault_ends_the_search_where_it_happened() {
    let codes = || [flat(0x100), flat(0x100)];
    let (result, record, ran_out) = searched(
        || sampled(Conversion::Never, Samples::OfDcos(|_| 100), IDLE),
        codes(),
        [0x100; 2],
    );
    assert_eq!(result, Err(PhyFault::SarReady));
    assert_eq!((record.count(), ran_out), (1, 1));
    for stuck in [0, 3, 4] {
        let (result, record, ran_out) = searched(
            || {
                sampled(
                    Conversion::After(0),
                    Samples::OfDcos(|_| 100),
                    PbusScript::StuckFrom(stuck),
                )
            },
            codes(),
            [0x100; 2],
        );
        assert_eq!(result, Err(PhyFault::Pbus), "{stuck}");
        assert_eq!((record.count(), ran_out), (1, 1), "{stuck}");
    }
}

/// A row as the vendor's run measures it: its word, the codes each
/// component measures and the codes found.
struct Row {
    word: [u16; 4],
    codes: [Vec<u16>; 2],
    found: [u16; 2],
}

/// The vendor's `phy_txdc_cal_pwdet_init` in `mode` over rows whose
/// searches measure as `rows` says: in its path (the TX clock, the power
/// detector, PBUS's debug mode), TX and RX off, the wide tone at 0x200 and
/// 120, 1 µs, TX on; in Bluetooth's graph the baseband's first result
/// forced with its bit 1 set and the TX path; the SAR's TX DC mode; then
/// for the rows of gains 0, 0x80 and 0x100 the TX path (0x1ef, the last
/// 0x1e7) and the gain forced, and the row's search. Its take-down on every
/// way out: the default codes and TX off, each whatever the others did,
/// the wide tone stopped at 0x80 and 120, the work mode, the TX clock off.
///
/// SOURCE: rev0 ROM `phy_txdc_cal_pwdet_init`.
fn vendor_tx_dc_pwdet<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    mode: PhyTxDcPwdetMode,
    rows: &[Row; 3],
) {
    use oer_chips_esp32s31_hal::{
        radio::phy::{pbus, power_detector},
        system::owner::SharedPhyAccess,
        types::PhyClockPair,
    };
    pbus::configure_tx_clock(hardware, PhyClockPair::Enabled);
    power_detector::configure_enabled(hardware);
    oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
    let body = |hardware: &mut Marked<'_, '_, A>| {
        if !forced(counter, hardware, &TX_OFF) || !forced(counter, hardware, &RX_OFF) {
            return;
        }
        hardware.start_calibration_tone(0x200, 120);
        settle(counter, 1);
        if !forced(counter, hardware, &TX_ON) {
            return;
        }
        if let PhyTxDcPwdetMode::Bluetooth = mode {
            let first = pbus::read_result(hardware, crate::analog::pbus::BB_FIRST);
            if !forced(
                counter,
                hardware,
                &[
                    (Bb, First, first | 2),
                    (
                        RftxA,
                        Second,
                        u16::from(crate::analog::pbus::BLUETOOTH_TX_PATH) << 3,
                    ),
                ],
            ) {
                return;
            }
        }
        power_detector::configure_txdc_sar(hardware);
        for (row, (path, gain)) in rows.iter().zip([(0x1ef, 0), (0x1ef, 0x80), (0x1e7, 0x100)]) {
            if !forced(
                counter,
                hardware,
                &[(RftxB, First, path), (Bb, Second, gain)],
            ) || !vendor_search(counter, hardware, row.word, &row.codes, row.found)
            {
                return;
            }
        }
    };
    body(hardware);
    for (selector, path, value) in [
        (DcoA, First, 0x100),
        (DcoB, First, 0x100),
        (DcoA, Second, 0x100),
        (DcoB, Second, 0x100),
    ]
    .into_iter()
    .chain(TX_OFF)
    {
        let _ended = vendor_force(counter, hardware, selector, path, value);
    }
    hardware.stop_calibration_tone(0x80, 120);
    work_mode(counter, hardware);
    pbus::configure_tx_clock(hardware, PhyClockPair::Disabled);
}

/// The TX DC by the power detector in `mode` from `dco` over `make`
/// against the vendor's measuring each row as `rows` says: its result, its
/// record and the waits the vendor's run found running out.
fn run(
    make: impl Fn() -> Devices,
    mode: PhyTxDcPwdetMode,
    rows: [Row; 3],
) -> (Result<PhyTxDcPwdetOutcome, PhyFault>, PhyRecord, u16) {
    let dco = rows.each_ref().map(|row| row.word);
    let ran_out = core::cell::Cell::new(0);
    let (result, record) = same(
        make,
        |counter, hardware, record| {
            let mut place = crate::tx::dc_offset::TxDc::with_power_detector_rows(dco);
            crate::tx::dc_power_detector::tx_dc_pwdet::<RomShortDelay, _, _>(
                counter,
                hardware,
                &mut place,
                mode,
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetector,
            )
            .map(|total_measurements| PhyTxDcPwdetOutcome {
                dco: place.power_detector_rows(),
                total_measurements,
            })
        },
        |counter, hardware| {
            vendor_tx_dc_pwdet(counter, hardware, mode, &rows);
            ran_out.set(counter.waits_run_out());
        },
    );
    (result, record, ran_out.get())
}

/// A row over a flat power from `word`: each component flat about its own
/// code, which it keeps.
fn flat_row(word: [u16; 4]) -> Row {
    let [_, _, first, second] = word;
    Row {
        word,
        codes: [flat(first), flat(second)],
        found: [first, second],
    }
}

/// `phy_txdc_cal_pwdet_init` in each graph, Bluetooth's over a first
/// result with its bit 1 clear and set: the rows searched in their path,
/// each keeping its word over a flat power.
#[test]
fn the_rows_are_searched_in_their_path() {
    for (mode, first) in [
        (PhyTxDcPwdetMode::Wifi, 0x81),
        (BLUETOOTH, 0x81),
        (BLUETOOTH, 0x83),
    ] {
        let (result, record, _) = run(
            || {
                let mut devices = powered(|_| 100);
                devices.fe.pbus = Pbus::with_bb_results(IDLE, Some([first, 0]));
                devices
            },
            mode,
            [flat_row(INITIAL), flat_row(INITIAL), flat_row(INITIAL)],
        );
        assert_eq!(record, PhyRecord::Clean, "{mode:?} {first:#x}");
        assert_eq!(
            result,
            Ok(PhyTxDcPwdetOutcome {
                dco: [INITIAL; 3],
                total_measurements: 612,
            }),
            "{mode:?} {first:#x}"
        );
    }
}

/// Each row's search starts from the row's own word: over a flat power
/// every row keeps it.
#[test]
fn each_row_is_searched_from_its_own_word() {
    let words = [
        [0x100; 4],
        [0x101, 0x0ff, 0x102, 0x0fe],
        [0x0f8, 0x108, 0x0f9, 0x107],
    ];
    let (result, record, _) = run(
        || powered(|_| 100),
        PhyTxDcPwdetMode::Wifi,
        words.map(flat_row),
    );
    assert_eq!(record, PhyRecord::Clean);
    assert_eq!(
        result,
        Ok(PhyTxDcPwdetOutcome {
            dco: words,
            total_measurements: 612,
        })
    );
}

/// A force test of the body that runs out ends it; the take-down tries
/// every force test of its own, each running out at the site, and the
/// body's fault is the answer: as many recorded as the vendor's run
/// counts.
#[test]
fn the_take_down_tries_every_force_test_after_the_body_s_fault() {
    let (result, record, ran_out) = run(
        || {
            sampled(
                Conversion::After(0),
                Samples::OfDcos(|_| 100),
                PbusScript::StuckFrom(0),
            )
        },
        PhyTxDcPwdetMode::Wifi,
        [flat_row(INITIAL), flat_row(INITIAL), flat_row(INITIAL)],
    );
    assert_eq!(result, Err(PhyFault::Pbus));
    assert_eq!((record.count(), ran_out), (10, 10));
    assert_eq!(
        record.last(),
        Some(ExhaustedWait {
            site: WaitSite::TxDcPowerDetector,
            transaction: Transaction::Pbus(ForceTest::new(PbusPoint::new(Rfrx, First), 0)),
        })
    );
}

/// A search's conversion that never reads ready ends the rows: the whole
/// take-down follows, the fault at the search's site.
#[test]
fn a_search_s_fault_takes_the_path_down() {
    let (result, record, ran_out) = run(
        || sampled(Conversion::Never, Samples::OfDcos(|_| 100), IDLE),
        PhyTxDcPwdetMode::Wifi,
        [flat_row(INITIAL), flat_row(INITIAL), flat_row(INITIAL)],
    );
    assert_eq!(result, Err(PhyFault::SarReady));
    assert_eq!((record.count(), ran_out), (1, 1));
    assert_eq!(
        record.last(),
        Some(ExhaustedWait {
            site: WaitSite::TxDcPowerDetectorSearch,
            transaction: Transaction::SarReady,
        })
    );
}

/// A counter that keeps each span's edge between the journal's accesses:
/// the edge and how many accesses the journal held when it came.
struct Spanned<'l, A: Answers> {
    log: &'l JournalLog<A>,
    edges: core::cell::RefCell<
        Vec<(
            crate::executor::wait::Span,
            crate::executor::wait::Edge,
            usize,
        )>,
    >,
}

impl<A: Answers> oer_portable_settle::SettleCounter for Spanned<'_, A> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.log.time().cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.log.time().sample()
    }
}

impl<A: Answers> crate::executor::wait::WaitTally for Spanned<'_, A> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
    fn span(&self, span: crate::executor::wait::Span, edge: crate::executor::wait::Edge) {
        let accesses = self.log.entries().len();
        self.edges.borrow_mut().push((span, edge, accesses));
    }
}

/// The search's span opens before its first access and closes after its
/// last, also when a fault ends it.
#[test]
fn the_search_is_one_span_from_its_first_access_to_its_last() {
    use crate::executor::wait::{
        Edge::{Began, Ended},
        Span::TxDcPowerDetector,
    };
    for (devices, ended) in [
        (powered(|_| 100), true),
        (
            sampled(Conversion::Never, Samples::OfDcos(|_| 100), IDLE),
            false,
        ),
        (
            sampled(
                Conversion::After(0),
                Samples::OfDcos(|_| 100),
                PbusScript::StuckFrom(3),
            ),
            false,
        ),
    ] {
        let mut log = JournalLog::new(devices);
        let memories = RadioMemories::new(&mut log, 0);
        let mut record = PhyRecord::Clean;
        let log = &log;
        let counter = Spanned {
            log,
            edges: core::cell::RefCell::new(Vec::new()),
        };
        let result = with_hardware(log, memories, |hardware| {
            crate::tx::dc_power_detector::tx_dc_pwdet_search::<RomShortDelay, _, _>(
                &counter,
                hardware,
                PhyTxDcPwdetSearchRequest {
                    identity: 1,
                    initial: INITIAL,
                },
                &mut crate::tx::sar::Unwatched,
                &mut record,
                WaitSite::TxDcPowerDetectorSearch,
            )
        })
        .expect("each memory holds its block's window");
        assert_eq!(result.is_ok(), ended);
        let accesses = log.entries().len();
        assert!(accesses > 0);
        assert_eq!(
            counter.edges.into_inner(),
            [
                (TxDcPowerDetector, Began, 0),
                (TxDcPowerDetector, Ended, accesses)
            ],
            "ended: {ended}"
        );
    }
}
