//! The TX DC offset's search over the models, against the vendor's order
//! written out on a journal of its own, each gain's codes written out; the
//! outcomes and the records against the vendor's arithmetic.

use super::*;
use crate::record::ExhaustedWait;
use crate::tx::dc_offset::{PhyTxDcMode, TxDc};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use oer_ip_espressif_fe_model::pbus::Pbus;
use oer_portable_time_values::Duration;

const RX_PATH: oer_ip_espressif_fe_block::pbus::PathValue = crate::analog::pbus::RX_PATH;
const BLUETOOTH: PhyTxDcMode = PhyTxDcMode::Bluetooth;

/// The TX DC word's reads of one gain over hardware ready at once: each of
/// its twelve iterations three of the trigger's, one of the ready poll's
/// and two of the comparators'; and the two of its clear.
const GAIN_READS: u32 = 12 * 6 + 2;

/// `phy_txdc_cal`'s eleven entry force tests.
const ENTRY: [(Selector, PbusPath, u16); 11] = [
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

/// The exit's seven force tests, the receive path's value `RX_PATH`.
const EXIT: [(Selector, PbusPath, u16); 7] = [
    (RftxA, First, 0),
    (RftxA, Second, 1),
    (RftxB, First, 0),
    (Rfrx, First, 0x40),
    (Rfrx, Second, RX_PATH.forced()),
    (Bb, First, 0x189),
    (Bb, Second, 0),
];

/// A gain's search as the vendor's run forces it: the I and Q codes of its
/// twelve iterations and the codes found.
#[derive(Clone, Copy)]
struct Codes {
    i: [u16; 12],
    q: [u16; 12],
    found: [u16; 2],
}

/// A code's twelve iterations whose comparators all read high: the steps
/// 124, 63, 32, 17, 9, 5, 3, 2, then 1, subtracted and held at 0.
const DOWN: [u16; 12] = [256, 132, 69, 37, 20, 11, 6, 3, 1, 0, 0, 0];
/// All low: added and held at 511.
const UP: [u16; 12] = [256, 380, 443, 475, 492, 501, 506, 509, 511, 511, 511, 511];

/// The models: each measurement ready as `ready` says, the comparators as
/// `i` and `q` say, PBUS as `pbus` says.
fn comparing(ready: Readiness, i: Comparator, q: Comparator, pbus: PbusScript) -> Devices {
    let mut devices = devices(Readiness::AtFirstRead, pbus);
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript { ready, i, q });
    devices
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

/// The vendor's search of one gain, in its tone: for each iteration Q then
/// I forced, 2 µs, the measurement triggered, its ready polled for one
/// observation settle of 20 µs (ours), the comparators read; the codes
/// found forced and the measurement cleared. Whether it ended.
fn vendor_search<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    codes: Codes,
) -> bool {
    for (i, q) in codes.i.into_iter().zip(codes.q) {
        if !forced(counter, hardware, &[(DcoB, First, q), (DcoA, First, i)]) {
            return false;
        }
        settle(counter, Duration::from_micros(2));
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .trigger_tx_dc_measurement();
        let ready = oer_portable_time_contracts_settle::settle(
            runs::poll(counter, Duration::from_micros(20)),
            || {
                oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                    .tx_dc_measurement_is_ready()
                    .then_some(())
            },
        );
        if ready.is_err() {
            counter.ran_out();
            return false;
        }
        let _comparators = oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .sample_tx_dc_comparators();
    }
    let [i, q] = codes.found;
    if !forced(counter, hardware, &[(DcoB, First, q), (DcoA, First, i)]) {
        return false;
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .clear_tx_dc_measurement();
    true
}

/// The vendor's `phy_txdc_cal` in `mode`, every gain searched as `codes`
/// says: PBUS's debug mode and the entry's force tests, in Bluetooth's
/// graph the baseband's first result forced with its bit 1 set and the TX
/// path; then each gain (Wi-Fi's 0, 128, 256, 32 and 160, Bluetooth's
/// first three): its three force tests, the TX clock, the tone at 600 and
/// 120 around its search, taken down by the wide tone's stop, the power
/// detector's tone stopped and 5 µs. A step that does not end ends it:
/// after the entry the exit's force tests, each whatever the others did;
/// then the work mode, whatever ended.
///
/// SOURCE: rev0 ROM `phy_txdc_cal`.
fn vendor_tx_dc<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    mode: PhyTxDcMode,
    codes: Codes,
) {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair;

    crate::analog::pbus::debug_mode(hardware);
    let mut entered = forced(counter, hardware, &ENTRY);
    let gains: &[u16] = match mode {
        PhyTxDcMode::Wifi => &[0, 128, 256, 32, 160],
        PhyTxDcMode::Bluetooth => {
            if entered {
                let first = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
                    .read_result(crate::analog::pbus::BB_FIRST);
                entered = forced(
                    counter,
                    hardware,
                    &[
                        (Bb, First, first.get() | 2),
                        (
                            RftxA,
                            Second,
                            u16::from(crate::analog::pbus::BLUETOOTH_TX_PATH.get()) << 3,
                        ),
                    ],
                );
            }
            &[0, 128, 256]
        }
    };
    if entered {
        for &gain in gains {
            if !forced(
                counter,
                hardware,
                &[
                    (Bb, Second, gain),
                    (DcoA, Second, 0x100),
                    (DcoB, Second, 0x100),
                ],
            ) {
                break;
            }
            oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
                .set_tx_clock_pair(PhyClockPair::Enabled);
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                .configure_power_control_tone(
                    crate::journal_runs::selector(600),
                    crate::journal_runs::attenuation(120),
                );
            let searched = vendor_search(counter, hardware, codes);
            // ROM `phy_start_tx_tone_step(0, 600, 0x78, 0, 0, 0)`: the
            // selectors and paths, 5 µs, then the stop control, the TX gain
            // compensation and the DAC scale.
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                .disarm_power_control_tone(
                    crate::journal_runs::selector(600),
                    crate::journal_runs::attenuation(120),
                );
            settle(counter, Duration::from_micros(5));
            oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                .release_power_control_tone();
            if !searched {
                break;
            }
        }
        for &(selector, path, value) in &EXIT {
            let _ended = vendor_force(counter, hardware, selector, path, value);
        }
    }
    work_mode(counter, hardware);
}

/// The TX DC in `mode` over `make` against the vendor's searching as
/// `codes` says: its result, its record and the waits the vendor's run
/// found running out.
fn run(
    make: impl Fn() -> Devices,
    mode: PhyTxDcMode,
    codes: Codes,
) -> (Result<TxDc, PhyFault>, PhyRecord, u16) {
    let ran_out = core::cell::Cell::new(0);
    let (result, record) = same(
        make,
        |counter, hardware, record| {
            let mut place = TxDc::UNMEASURED;
            crate::tx::dc_offset::tx_dc::<_>(
                counter,
                hardware,
                mode,
                &mut place,
                record,
                WaitSite::TxDcOffset,
            )
            // COPY: the comparison takes the place's value.
            .map(|written| written.place().clone())
        },
        |counter, hardware| {
            vendor_tx_dc(counter, hardware, mode, codes);
            ran_out.set(counter.waits_run_out());
        },
    );
    (result, record, ran_out.get())
}

/// `phy_txdc_cal` in Wi-Fi's graph: the entry's force tests, then for each
/// of the gains 0, 128, 256, 32 and 160 its twelve iterations; a code
/// whose comparators read high goes down to 0, low up to 511, and its
/// found code is the average of its last four.
#[test]
fn wi_fi_s_graph_searches_its_five_gains_between_the_entry_and_the_exit() {
    let (result, record, _) = run(
        || {
            comparing(
                Readiness::AtFirstRead,
                Comparator::Constant(true),
                Comparator::Constant(false),
                IDLE,
            )
        },
        PhyTxDcMode::Wifi,
        Codes {
            i: DOWN,
            q: UP,
            found: [0, 511],
        },
    );
    assert_eq!(record, PhyRecord::CLEAN);
    assert_eq!(
        result,
        Ok(TxDc::from_rows(
            [crate::TransmitDcPoints::of([0, 511, 256, 256]); 5]
        ))
    );
}

/// The found code sums the codes the last four iterations moved to,
/// rounded to the nearest by its 2: down to 1, then up by one each.
#[test]
fn the_found_code_averages_the_last_four_iterations_results() {
    // Each gain's iterations 0 to 7 read their comparators within the
    // first 48 of its reads: I high there, Q high after.
    let (result, record, _) = run(
        || {
            comparing(
                Readiness::AtFirstRead,
                Comparator::Cycling {
                    every: GAIN_READS,
                    from: 0,
                    until: 48,
                },
                Comparator::Cycling {
                    every: GAIN_READS,
                    from: 48,
                    until: GAIN_READS,
                },
                IDLE,
            )
        },
        PhyTxDcMode::Wifi,
        Codes {
            i: [256, 132, 69, 37, 20, 11, 6, 3, 1, 2, 3, 4],
            q: [256, 380, 443, 475, 492, 501, 506, 509, 511, 510, 509, 508],
            found: [4, 509],
        },
    );
    assert_eq!(record, PhyRecord::CLEAN);
    // I: 2, 3, 4, 5 after the iterations 8 to 11, (14 + 2) / 4.
    // Q: 510, 509, 508, 507, (2034 + 2) / 4.
    assert_eq!(
        result,
        Ok(TxDc::from_rows(
            [crate::TransmitDcPoints::of([4, 509, 256, 256]); 5]
        ))
    );
}

/// Bluetooth's graph: after the entry, the baseband's first path read
/// and forced with its bit 1 set, and the TX path forced; three gains,
/// 0, 128 and 256; the others keep their initial codes.
#[test]
fn bluetooth_s_graph_prepares_its_path_and_searches_three_gains() {
    // The baseband's first result with its bit 1 clear, and set.
    for first in [0x81, 0x83] {
        let (result, record, _) = run(
            || {
                let mut devices = comparing(
                    Readiness::AtFirstRead,
                    Comparator::Constant(false),
                    Comparator::Constant(true),
                    IDLE,
                );
                devices.fe.pbus = Pbus::with_bb_results(IDLE, Some([first, 0]));
                devices
            },
            BLUETOOTH,
            Codes {
                i: UP,
                q: DOWN,
                found: [511, 0],
            },
        );
        assert_eq!(record, PhyRecord::CLEAN, "{first:#x}");
        assert_eq!(
            result,
            Ok(TxDc::from_rows(
                [
                    [511, 0, 256, 256],
                    [511, 0, 256, 256],
                    [511, 0, 256, 256],
                    [256; 4],
                    [256; 4],
                ]
                .map(crate::TransmitDcPoints::of)
            )),
            "{first:#x}"
        );
    }
}

/// A force test of the entry that runs out takes down the work mode
/// alone; one after it, the exit's force tests too, each running out and
/// recorded: as many as the vendor's run counts.
#[test]
fn a_force_test_that_runs_out_ends_the_search_and_takes_its_levels_down() {
    for mode in [PhyTxDcMode::Wifi, BLUETOOTH] {
        let prefix = match mode {
            PhyTxDcMode::Wifi => 0,
            PhyTxDcMode::Bluetooth => 2,
        };
        // Through the first gain's first force test.
        for stuck in 0..=ENTRY.len() + prefix {
            let (result, record, ran_out) = run(
                || {
                    comparing(
                        Readiness::AtFirstRead,
                        Comparator::Constant(true),
                        Comparator::Constant(false),
                        PbusScript::StuckFrom(stuck),
                    )
                },
                mode,
                Codes {
                    i: DOWN,
                    q: UP,
                    found: [0, 511],
                },
            );
            assert_eq!(result, Err(PhyFault), "{mode:?} {stuck}");
            let expected = if stuck < ENTRY.len() + prefix {
                1
            } else {
                1 + 7
            };
            assert_eq!(ran_out, expected, "{mode:?} {stuck}");
            assert_eq!(record.count(), ran_out, "{mode:?} {stuck}");
            assert!(
                matches!(
                    record.last(),
                    Some(ExhaustedWait {
                        site: WaitSite::TxDcOffset,
                        transaction: Transaction::Pbus(_),
                    })
                ),
                "{mode:?} {stuck}"
            );
        }
    }
}

/// Comparators that never read ready end the gain: the tone taken down,
/// the exit's force tests, the work mode; nothing measured after.
#[test]
fn comparators_that_never_read_ready_take_every_level_down() {
    let (result, record, ran_out) = run(
        || {
            comparing(
                Readiness::Never,
                Comparator::Constant(true),
                Comparator::Constant(false),
                IDLE,
            )
        },
        PhyTxDcMode::Wifi,
        Codes {
            i: DOWN,
            q: UP,
            found: [0, 511],
        },
    );
    assert_eq!(result, Err(PhyFault));
    assert_eq!((record.count(), ran_out), (1, 1));
    assert_eq!(
        record.last(),
        Some(ExhaustedWait {
            site: WaitSite::TxDcOffset,
            transaction: Transaction::TxDcReady,
        })
    );
}
