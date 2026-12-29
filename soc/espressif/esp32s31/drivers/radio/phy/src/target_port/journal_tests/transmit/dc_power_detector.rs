//! The TX DC search by the power detector over the models, against the
//! vendor's order written out on a journal of its own, each measured code
//! written out; the outcomes and the records against the vendor's.

use super::*;
use crate::record::ExhaustedWait;
use crate::tx::dc_power_detector::{
    PhyTxDcPwdetMode, PhyTxDcPwdetSearchOutcome, PhyTxDcPwdetSearchRequest,
};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use oer_ip_espressif_fe_block::pbus::{ForceTest, PbusPoint};
use oer_ip_espressif_fe_model::pbus::Pbus;
use oer_portable_time_values::Duration;
use std::{vec, vec::Vec};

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

/// The codes of a component whose power is flat about `base`: one fit's
/// three points a spacing apart, which have no vertex.
fn flat(base: u16) -> Vec<u16> {
    vec![base - 12, base, base + 12]
}

/// The vendor's force tests of `forces` in order, ending at the first that
/// runs out: whether all ended.
fn forced<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
) -> bool {
    forces.iter().all(|&(selector, path, value)| {
        vendor_force(counter, hardware, selector, path, value).is_ok()
    })
}

/// The vendor's four DCO force tests of `word`.
fn forced_word<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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

/// The search as its measured codes say: each measurement the word's
/// four force tests, 10 µs and two tone conversions with the arm cleared,
/// as the vendor's `phy_txdc_cal_pwdet_new` measures; the first
/// component's codes over `initial`, the second's over the first's
/// `found`, then the found word forced. Whether it ended.
fn measured_search<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
            settle(counter, Duration::from_micros(10));
            for _ in 0..2 {
                if vendor_conversion(
                    counter,
                    hardware,
                    crate::tx::sar::ReadyPoll::Tone,
                    crate::tx::sar::ToneArm::Kept,
                )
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
            crate::tx::dc_power_detector::tx_dc_pwdet_search::<_, _>(
                counter,
                hardware,
                PhyTxDcPwdetSearchRequest {
                    row: oer_portable_values_bounded::Index::constant::<1>(),
                    initial: crate::TransmitDcPoints::of(INITIAL),
                },
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetectorSearch,
            )
        },
        |counter, hardware| {
            let _ended = measured_search(counter, hardware, INITIAL, &codes, found);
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
fn outcome(dco: [u16; 4], measurements: u8) -> PhyTxDcPwdetSearchOutcome {
    PhyTxDcPwdetSearchOutcome {
        dco: crate::TransmitDcPoints::of(dco),
        measurements,
    }
}

/// A bowl whose least lies at the codes 0x104 and 0xfb: within a
/// spacing of the start, an exact parabola in each component.
fn bowl([a, b]: [u16; 2]) -> u16 {
    let rise = |code: u16, least: u16| code.abs_diff(least).pow(2);
    100 + rise(a, 0x104) + rise(b, 0xfb)
}

/// Each component's least is found by one fit of three points twelve
/// codes apart, the second's over the first's result; the found word is
/// forced last and the record stays clean.
#[test]
fn the_search_finds_each_component_s_least_power_in_turn() {
    assert_eq!(
        searched(|| powered(bowl), [flat(0x100), flat(0x100)], [0x104, 0xfb],),
        (
            Ok(outcome([0x100, 0x100, 0x104, 0xfb], 6)),
            PhyRecord::CLEAN,
            0
        )
    );
}

/// A flat power has no vertex: each component keeps its least reading's
/// code, the centre's of three equal ones, after one fit, and the record
/// keeps each miss, the last with its row and component.
#[test]
fn a_flat_power_keeps_the_initial_word_and_records_each_miss() {
    let (result, record, ran_out) =
        searched(|| powered(|_| 100), [flat(0x100), flat(0x100)], [0x100; 2]);
    assert_eq!((result, ran_out), (Ok(outcome(INITIAL, 6)), 0));
    assert_eq!(record.count(), 0);
    assert_eq!(
        record.vertices(),
        crate::record::Vertices::Missed {
            last: crate::record::MissedVertex {
                row: oer_portable_values_bounded::Index::constant::<1>(),
                component: crate::tx::dc_power_detector::Component::Second,
                fits: 1,
                code: crate::TransmitDcCode::of(0x100),
            },
            count: core::num::NonZeroU16::new(2).unwrap(),
        }
    );
}

/// A least forty codes from the start: each fit without a vertex moves a
/// spacing towards the lower readings and measures the one code it adds,
/// until the vertex lies within the points.
#[test]
fn a_far_least_is_reached_a_spacing_a_fit() {
    assert_eq!(
        searched(
            || powered(|[a, _]| 100 + a.abs_diff(0x128).pow(2) / 4),
            [vec![0xf4, 0x100, 0x10c, 0x118, 0x124, 0x130], flat(0x100),],
            [0x128, 0x100],
        ),
        (
            Ok(outcome([0x100, 0x100, 0x128, 0x100], 9)),
            {
                let mut record = PhyRecord::CLEAN;
                record.missed_vertex(crate::record::MissedVertex {
                    row: oer_portable_values_bounded::Index::constant::<1>(),
                    component: crate::tx::dc_power_detector::Component::Second,
                    fits: 1,
                    code: crate::TransmitDcCode::of(0x100),
                });
                record
            },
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
    assert_eq!(result, Err(PhyFault));
    assert_eq!((record.count(), ran_out), (1, 1));
    assert_eq!(
        record.last_cause(),
        Some((
            WaitSite::TxDcPowerDetectorSearch,
            crate::record::Cause::SarReady
        ))
    );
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
        assert_eq!(result, Err(PhyFault), "{stuck}");
        assert_eq!((record.count(), ran_out), (1, 1), "{stuck}");
        assert_eq!(
            record.last_cause(),
            Some((
                WaitSite::TxDcPowerDetectorSearch,
                crate::record::Cause::Pbus
            )),
            "{stuck}"
        );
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    mode: PhyTxDcPwdetMode,
    rows: &[Row; 3],
) {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair;

    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .set_tx_clock_pair(PhyClockPair::Enabled);
    crate::hardware::configure_phy_power_detector_enabled(hardware);
    crate::analog::pbus::debug_mode(hardware);
    let body = |hardware: &mut Journalled<'_, '_, A>| {
        if !forced(counter, hardware, &TX_OFF) || !forced(counter, hardware, &RX_OFF) {
            return;
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .start_calibration_tone(
                crate::journal_runs::selector(0x200),
                crate::journal_runs::attenuation(120),
            );
        settle(counter, Duration::from_micros(1));
        if !forced(counter, hardware, &TX_ON) {
            return;
        }
        if let PhyTxDcPwdetMode::Bluetooth = mode {
            let first = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
                .read_result(crate::analog::pbus::BB_FIRST);
            if !forced(
                counter,
                hardware,
                &[
                    (Bb, First, first.get() | 2),
                    (
                        RftxA,
                        Second,
                        crate::analog::pbus::BLUETOOTH_TX_PATH.forced() << 3,
                    ),
                ],
            ) {
                return;
            }
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .configure_txdc_power_detector_sar();
        for (row, (path, gain)) in rows.iter().zip([(0x1ef, 0), (0x1ef, 0x80), (0x1e7, 0x100)]) {
            if !forced(
                counter,
                hardware,
                &[(RftxB, First, path), (Bb, Second, gain)],
            ) || !measured_search(counter, hardware, row.word, &row.codes, row.found)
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
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware).stop_calibration_tone(
        crate::journal_runs::selector(0x80),
        crate::journal_runs::attenuation(120),
    );
    work_mode(counter, hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .set_tx_clock_pair(PhyClockPair::Disabled);
}

/// What a run left: the three rows, as the vendor's words, and its count.
#[derive(Debug, Eq, PartialEq)]
struct Revised {
    dco: [[u16; 4]; 3],
    total_measurements: u16,
}

/// The TX DC by the power detector in `mode` from `dco` over `make`
/// against the vendor's measuring each row as `rows` says: its result, its
/// record and the waits the vendor's run found running out.
fn run(
    make: impl Fn() -> Devices,
    mode: PhyTxDcPwdetMode,
    rows: [Row; 3],
) -> (Result<Revised, PhyFault>, PhyRecord, u16) {
    let dco = rows.each_ref().map(|row| row.word);
    let ran_out = core::cell::Cell::new(0);
    let (result, record) = same(
        make,
        |counter, hardware, record| {
            let mut place = crate::tx::dc_offset::TxDc::with_power_detector_rows(
                dco.map(crate::TransmitDcPoints::of),
            );
            crate::tx::dc_power_detector::tx_dc_pwdet::<_, _>(
                counter,
                hardware,
                &mut place,
                mode,
                &mut crate::tx::sar::Unwatched,
                record,
                WaitSite::TxDcPowerDetector,
            )
            .map(|total_measurements| Revised {
                dco: place.power_detector_rows().map(|points| {
                    points
                        .codes()
                        .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get)
                }),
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

/// The record of three rows over a flat power: each component missed its
/// vertex, the last the third row's second, keeping `code`.
fn six_missed(code: u16) -> PhyRecord {
    let mut record = PhyRecord::CLEAN;
    for _ in 0..6 {
        record.missed_vertex(crate::record::MissedVertex {
            row: oer_portable_values_bounded::Index::constant::<2>(),
            component: crate::tx::dc_power_detector::Component::Second,
            fits: 1,
            code: crate::TransmitDcCode::of(code),
        });
    }
    record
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
        assert_eq!(record, six_missed(0x100), "{mode:?} {first:#x}");
        assert_eq!(
            result,
            Ok(Revised {
                dco: [INITIAL; 3],
                total_measurements: 18,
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
    assert_eq!(record, six_missed(0x107));
    assert_eq!(
        result,
        Ok(Revised {
            dco: words,
            total_measurements: 18,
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
    assert_eq!(result, Err(PhyFault));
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
    for (mode, site) in [
        (PhyTxDcPwdetMode::Wifi, WaitSite::TxDcPowerDetectorSearch),
        (BLUETOOTH, WaitSite::BluetoothTxDcPowerDetectorSearch),
    ] {
        let (result, record, ran_out) = run(
            || sampled(Conversion::Never, Samples::OfDcos(|_| 100), IDLE),
            mode,
            [flat_row(INITIAL), flat_row(INITIAL), flat_row(INITIAL)],
        );
        assert_eq!(result, Err(PhyFault), "{mode:?}");
        assert_eq!((record.count(), ran_out), (1, 1), "{mode:?}");
        assert_eq!(
            record.last(),
            Some(ExhaustedWait {
                site,
                transaction: Transaction::SarReady,
            }),
            "{mode:?}"
        );
    }
}
