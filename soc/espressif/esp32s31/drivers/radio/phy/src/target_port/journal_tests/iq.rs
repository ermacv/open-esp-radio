//! The RX IQ's procedures over the models, each against the vendor's
//! order written out on a journal of its own; the outcomes and the
//! records against the vendor's arithmetic; each procedure's declared
//! longest run, and each IQ bound's sum ([`bounds`]).

use super::receive::{vendor_disable, vendor_enable, vendor_poll};
use super::transmit::{
    iq::{vendor_loopback, vendor_write},
    vendor_byte,
};
use crate::analog::rfpll::journal_tests::{AT_ONCE, CountedSpace, Synthesizer};
use crate::journal_runs::{self as runs, same, settle, vendor_force, work_mode};
use crate::rx::iq::{
    PhyRxIqCoverOutcome, PhyRxIqCoverRequest, PhyRxIqDataOutcome, PhyRxIqDataRequest,
    PhyRxIqGainOutcome, PhyRxIqGainParameters, PhyRxIqInitParameters, PhyRxIqRfCalibrationRequest,
    rx_iq_cover, rx_iq_data, rx_iq_gain, rx_iq_init, rx_iq_mismatch, rx_iq_rf_calibration,
    rx_iq_total_power,
};
use crate::{
    analog::pbus::{PbusPath, PbusPoint, Selector},
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use oer_portable_machine_model::{Answers, AsWritten};
use oer_soc_espressif_esp32s31_hal::radio::phy::baseband;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;
use oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator;
use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
use oer_soc_espressif_esp32s31_hal::radio::phy::rx_dco;
use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_soc_espressif_esp32s31_hal::types::PhyClockPair;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Accumulators;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Activity;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Estimator;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::EstimatorScript;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Readiness;
use oer_soc_espressif_esp32s31_testing_models::phy::iq_estimator::Signal;
use std::vec::Vec;

/// The chip's blocks over the models.
type Journalled<'h, 'a, A> = runs::Journalled<'h, 'a, A>;

/// The analog registers of every run: the synthesizer's bytes, locked at
/// once, every other register as written.
type Space = CountedSpace<fn(Address, u32) -> Option<u8>>;

fn synthesizer(address: Address, earlier: u32) -> Option<u8> {
    Synthesizer::SHORT.byte(address, earlier)
}

/// The models: the estimator as `estimator` says, PBUS and the analog
/// hosts idle at once, the synthesizer ready at once.
fn models(estimator: EstimatorScript) -> PhyDevices<AsWritten, Space> {
    let mut devices = crate::analog::rfpll::journal_tests::models(
        AT_ONCE,
        CountedSpace::new(synthesizer as fn(Address, u32) -> Option<u8>),
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.estimator = Estimator::new(estimator);
    devices
}

/// The estimator ready at its first read, never active, its I and Q
/// accumulators zero, its power accumulator `power`, its signal words as
/// `signal` says.
fn estimating(power: i32, signal: Signal) -> EstimatorScript {
    EstimatorScript {
        ready: Readiness::After(0),
        activity: Activity::First(0),
        accumulators: Accumulators::Constant([0, 0, power]),
        signal,
    }
}

/// The signal words whose mismatch at exponent 14 (each word `>> 12`)
/// corrects the gain by `sum - 256` and the phase by about `difference`:
/// the sums of I and Q `sum` and `512 - sum`, the difference of I
/// `difference`, of Q zero.
const fn words(sum: i32, difference: i32) -> [i32; 4] {
    [sum << 12, difference << 12, 0, (512 - sum) << 12]
}

/// The words of every run that does not say otherwise: corrections of 3
/// and 2.
const A: [i32; 4] = words(259, 2);

/// A cover's three writes of the RX coefficients, gain over phase: each
/// pass's, then the last.
type Cover = [(i8, i8); 3];

/// The cover over [`A`]: 3 and -2 a pass.
const COVER_A: Cover = [(0, 0), (3, -2), (6, -4)];

/// The vendor's estimate (`phy_iq_est_enable`, the poll, the read,
/// `phy_iq_est_disable`) at `control`: ready, at its first read and then
/// `read`; not, after the poll's 10 000 reads, with no read. The disable
/// runs either way. Whether it was ready.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_iq_est_enable`,
/// `phy_iq_est_disable`).
fn vendor_estimate<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    control: u16,
    ready: crate::wait::Seen,
    read: impl FnOnce(&mut Journalled<'_, '_, A>),
) -> bool {
    vendor_enable(counter, hardware, control);
    let seen = ready == crate::wait::Seen::Ready;
    vendor_poll(counter, hardware, if seen { 0 } else { 10_000 }, ready);
    if seen {
        read(hardware);
    }
    vendor_disable(counter, hardware);
    seen
}

/// The vendor's mismatch (`phy_rxiq_get_mis`) at `control`: its estimate
/// reading the four signal words.
///
/// SOURCE: ROM `phy_rxiq_get_mis`.
fn vendor_mismatch<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    control: u16,
    ready: crate::wait::Seen,
) -> bool {
    vendor_estimate(counter, hardware, control, ready, |hardware| {
        let _words = iq_estimator::read_rxiq_mismatch(hardware);
    })
}

/// The vendor's total power: its estimate at 0x3ff reading the power
/// accumulator.
///
/// SOURCE: libphy `phy_set_rx_gain_cal_iq_new`.
fn vendor_total_power<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    ready: crate::wait::Seen,
) -> bool {
    vendor_estimate(counter, hardware, 0x3ff, ready, |hardware| {
        let _power = iq_estimator::read_total_power(hardware);
    })
}

/// The vendor's cover (`phy_rxiq_cover_mg_mp`) at `control`: two passes
/// of `writes`' coefficients, gain then phase, and the mismatch; then the
/// last coefficients. Whether it ended.
///
/// SOURCE: ROM `phy_rxiq_cover_mg_mp`.
fn vendor_cover<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    control: u16,
    [first, second, (gain, phase)]: Cover,
    ready: crate::wait::Seen,
) -> bool {
    for (gain, phase) in [first, second] {
        hardware.set_rx_iq_gain_coefficient(gain);
        hardware.set_rx_iq_phase_coefficient(phase);
        if !vendor_mismatch(counter, hardware, control, ready) {
            return false;
        }
    }
    hardware.set_rx_iq_gain_coefficient(gain);
    hardware.set_rx_iq_phase_coefficient(phase);
    true
}

/// The vendor's RF calibration (`phy_rfcal_rxiq`) at `attenuation`: the
/// calibration mode, the power control tone with the selector 0x80, the
/// cover at exponent 14 writing `cover`, the tone stopped. Whether it
/// ended.
///
/// SOURCE: ROM `phy_rfcal_rxiq`.
fn vendor_rf_calibration<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    attenuation: u8,
    cover: Cover,
    ready: crate::wait::Seen,
) -> bool {
    hardware.configure_rx_iq_calibration_mode();
    hardware.configure_power_control_tone(0x80, attenuation);
    let ended = vendor_cover(counter, hardware, 0x4000, cover, ready);
    hardware.stop_power_detector_tone();
    ended
}

/// The vendor's data (`phy_get_rfcal_rxiq_data`) at `attenuation`: an RF
/// calibration a cover of `covers`. Whether it ended.
///
/// SOURCE: libphy `phy_get_rfcal_rxiq_data`.
fn vendor_data<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    attenuation: u8,
    covers: &[Cover],
) -> bool {
    covers.iter().all(|&cover| {
        vendor_rf_calibration(
            counter,
            hardware,
            attenuation,
            cover,
            crate::wait::Seen::Ready,
        )
    })
}

/// The vendor's RX DC offset under the search (`phy_pbus_rx_dco_cal`):
/// the control cleared, the BB group's second result read, the set-up's
/// four force tests (`initial` at the first paths, both second paths
/// 0x100), each round's two codes of `rounds`, 10 µs and its estimate at
/// 0x0fa0; the control left. Whether it ended.
///
/// SOURCE: ROM_REV0_PHY_RX_DCO_CAL.
fn vendor_dc_offset<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    [i, q]: [u16; 2],
    rounds: &[[u16; 2]],
    ready: crate::wait::Seen,
) -> bool {
    rx_dco::clear_control(hardware);
    let _result = pbus::read_result(hardware, PbusPoint::new(Bb, Second));
    let ended = 'run: {
        for (selector, path, value) in [
            (DcoA, First, i),
            (DcoB, First, q),
            (DcoA, Second, 0x100),
            (DcoB, Second, 0x100),
        ] {
            if vendor_force(counter, hardware, selector, path, value).is_err() {
                break 'run false;
            }
        }
        for &[i, q] in rounds {
            if vendor_force(counter, hardware, DcoA, First, i).is_err()
                || vendor_force(counter, hardware, DcoB, First, q).is_err()
            {
                break 'run false;
            }
            settle(counter, 10);
            if !vendor_estimate(counter, hardware, 0x0fa0, ready, |hardware| {
                let _accumulators = iq_estimator::read_dc_iq_accumulators(hardware);
            }) {
                break 'run false;
            }
        }
        true
    };
    rx_dco::leave_control(hardware);
    ended
}

/// The loopback's seven gain force tests of the search at the baseband
/// gain `baseband`, with the RX path `phy_param[2]` = 0xbf.
///
/// SOURCE: libphy `phy_set_rx_gain_cal_iq_new`.
const fn loopback_gain(baseband: u16) -> [(Selector, PbusPath, u16); 7] {
    [
        (RftxA, Second, 1),
        (RftxA, First, 0x83),
        (RftxB, First, 0x1c0),
        (Rfrx, First, 0x43),
        (Rfrx, Second, 0xbf),
        (Bb, First, 0x1f9),
        (Bb, Second, baseband),
    ]
}

/// One pass of the search: its baseband gain, its tone's attenuation, its
/// DC offset's first codes and rounds.
#[derive(Clone, Copy)]
struct Pass {
    baseband: u16,
    attenuation: u8,
    dc_offset: [u16; 2],
    rounds: &'static [[u16; 2]],
}

/// A pass whose DC offset is within its threshold at once, from I and Q
/// 0x100.
const fn pass(baseband: u16, attenuation: u8) -> Pass {
    Pass {
        baseband,
        attenuation,
        dc_offset: [0x100, 0x100],
        rounds: &[[0x100, 0x100]],
    }
}

/// What a search does: channel six's D-code bytes when it writes them,
/// the loopback TX coefficients it writes, its passes, then the data at
/// `attenuation` over `covers`.
#[derive(Clone, Copy)]
struct Search {
    dcodes: Option<[u8; 2]>,
    loopback: (i8, i8),
    passes: &'static [Pass],
    /// After the last measurement, when it was outside the window: the
    /// loopback's gains and the DC offset set again (its `attenuation`
    /// unused).
    last: Option<Pass>,
    attenuation: u8,
    covers: &'static [Cover],
}

/// The search of every run that does not say otherwise: one pass inside
/// the window, the D-codes 0x21 and 0x1e, the loopback word [`LOOPBACK`],
/// two calibrations over [`A`].
const ONE_PASS: Search = Search {
    dcodes: Some([0x61, 0x5e]),
    loopback: (20, 53),
    passes: &[pass(0x20, 0x30)],
    last: None,
    attenuation: 0x30,
    covers: &[COVER_A, COVER_A],
};

/// The loopback TX-IQ word: the gain 20 over the phase 53.
const LOOPBACK: u16 = 0x0a35;

/// The vendor's search (`phy_set_rx_gain_cal_iq_new(0, …)`) as `search`
/// says: each pass's seven gain forces; on the first, the D-codes' bytes
/// and the loopback TX coefficients, gain then phase; the DC offset; the
/// tone's two forces; the library's tone at the pass's attenuation with
/// the selector 0x80 around the total power; after the last measurement,
/// when it was outside the window, the gains and the DC offset once more
/// (`last`); then the data. The first estimate ready as `ready` says.
/// Whether it ended.
///
/// SOURCE: libphy `phy_set_rx_gain_cal_iq_new`, `phy_set_lb_txiq_new`.
fn vendor_search<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    search: Search,
    ready: crate::wait::Seen,
) -> bool {
    use crate::analog::i2c::analog_i2c::rfpll::{
        dcode_0_source_select::EXTERNAL_DCODE_0, dcode_1_source_select::EXTERNAL_DCODE_1,
    };
    for (index, pass) in search.passes.iter().enumerate() {
        for (selector, path, value) in loopback_gain(pass.baseband) {
            if vendor_force(counter, hardware, selector, path, value).is_err() {
                return false;
            }
        }
        if index == 0 {
            if let Some([first, second]) = search.dcodes
                && !(vendor_write(counter, hardware, EXTERNAL_DCODE_0.address(), first)
                    && vendor_write(counter, hardware, EXTERNAL_DCODE_1.address(), second))
            {
                return false;
            }
            let (gain, phase) = search.loopback;
            hardware.set_tx_iq_gain_coefficient(gain);
            hardware.set_tx_iq_phase_coefficient(phase);
        }
        if !vendor_dc_offset(counter, hardware, pass.dc_offset, pass.rounds, ready) {
            return false;
        }
        for value in [0, 0x1f9] {
            if vendor_force(counter, hardware, Bb, First, value).is_err() {
                return false;
            }
        }
        hardware.start_calibration_tone(0x80, pass.attenuation);
        let ended = vendor_total_power(counter, hardware, crate::wait::Seen::Ready);
        hardware.stop_calibration_tone_paths();
        if !ended {
            return false;
        }
    }
    if let Some(last) = search.last {
        for (selector, path, value) in loopback_gain(last.baseband) {
            if vendor_force(counter, hardware, selector, path, value).is_err() {
                return false;
            }
        }
        if !vendor_dc_offset(counter, hardware, last.dc_offset, last.rounds, ready) {
            return false;
        }
    }
    vendor_data(counter, hardware, search.attenuation, search.covers)
}

/// The root's seven force tests that turn the receive path on, with the
/// RX path `phy_param[2]` = 0xbf.
///
/// SOURCE: libphy `phy_rxiq_cal_init`.
const RX_ON: [(Selector, PbusPath, u16); 7] = [
    (RftxA, First, 0),
    (RftxA, Second, 1),
    (RftxB, First, 0),
    (Rfrx, First, 0x40),
    (Rfrx, Second, 0xbf),
    (Bb, First, 0x189),
    (Bb, Second, 0),
];

/// The root's five force tests that turn the transmit path off.
///
/// SOURCE: libphy `phy_rxiq_cal_init`.
const TX_OFF: [(Selector, PbusPath, u16); 5] = [
    (RftxA, First, 0),
    (RftxB, First, 0),
    (Bb, First, 0),
    (Bb, Second, 0),
    (Rfrx, First, 0),
];

/// The vendor's root (`phy_rxiq_cal_init(0, …, 0)`): the table frequency
/// 2 437 MHz (`phy_set_channel_rfpll_freq_new(0x985, …, 0)`, no capacitor
/// search); the TX capacitance's byte `capacitance`; the root's status, PBUS
/// in its debug mode, the receive path's seven forces, the loopback on;
/// the correction mode's begin, the search as `search` says, its end;
/// then, whatever came before, the loopback off, the transmit path's five
/// forces each whatever the others did, PBUS's work mode. The frequency is
/// a child with tests of its own: it runs here as it is. A step that does
/// not end ends what follows it but the take-down.
///
/// SOURCE: libphy `phy_rxiq_cal_init`.
fn vendor_root<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    capacitance: u8,
    search: Search,
    ready: crate::wait::Seen,
) {
    let mut record = PhyRecord::CLEAN;
    if crate::analog::rfpll::set_table_frequency::<_>(
        counter,
        hardware,
        crate::analog::rfpll::table_frequency!(0x985),
        &mut record,
        WaitSite::RxIqInitFrequency,
    )
    .is_err()
        || !vendor_byte(counter, hardware, capacitance)
    {
        return;
    }
    baseband::configure_rxiq_root_status(hardware);
    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
    let set_up = RX_ON.iter().all(|&(selector, path, value)| {
        vendor_force(counter, hardware, selector, path, value).is_ok()
    }) && vendor_loopback(counter, hardware, PhyClockPair::Enabled);
    if set_up {
        baseband::begin_rxiq_root_correction(hardware);
        let _ended = vendor_search(counter, hardware, search, ready);
        baseband::end_rxiq_root_correction(hardware);
    }
    let _ended = vendor_loopback(counter, hardware, PhyClockPair::Disabled);
    for (selector, path, value) in TX_OFF {
        let _ended = vendor_force(counter, hardware, selector, path, value);
    }
    work_mode(counter, hardware);
}

/// The root's parameters.
const fn root_parameters() -> PhyRxIqInitParameters {
    PhyRxIqInitParameters {
        capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
        channel_6_dcode: [0x21, 0x1e],
        loopback_tx_iq: LOOPBACK,
    }
}

/// The root over `make` with `parameters`, against the vendor's writing
/// the capacitance's byte `capacitance` and searching as `search` says:
/// its result and its record.
fn rooted<A: Answers>(
    make: impl Fn() -> A,
    parameters: PhyRxIqInitParameters,
    capacitance: u8,
    search: Search,
    ready: crate::wait::Seen,
) -> (Result<u16, PhyFault>, PhyRecord) {
    same(
        make,
        |counter, hardware, record| rx_iq_init::<_, _>(counter, hardware, &parameters, record),
        |counter, hardware| vendor_root(counter, hardware, capacitance, search, ready),
    )
}

/// The record of one estimate that never read ready, at `site`.
fn never_ready(site: WaitSite) -> PhyRecord {
    let mut record = PhyRecord::CLEAN;
    record.exhausted(site, Transaction::EstimatorReady);
    record
}

/// `phy_iq_est_enable`, the poll, the read and `phy_iq_est_disable`: the
/// total power's accumulator `>> 7`, arithmetic; a poll that never sees
/// ready disables the estimator all the same and answers its fault, the
/// record keeping the site.
#[test]
fn the_total_power_is_one_estimate_whole_its_accumulator_over_128() {
    let total = |script: EstimatorScript, ready| {
        same(
            || models(script),
            |counter, hardware, record| {
                rx_iq_total_power::<_>(counter, hardware, 0x3ff, record, WaitSite::RxIqGain)
            },
            |counter, hardware| {
                let _ended = vendor_total_power(counter, hardware, ready);
            },
        )
    };
    for (power, expected) in [(0x0123_4580, 0x0002_468b), (-0x100, -2), (0x7f, 0)] {
        assert_eq!(
            total(
                estimating(power, Signal::Constant([0; 4])),
                crate::wait::Seen::Ready
            ),
            (Ok(expected), PhyRecord::CLEAN),
            "{power:#x}"
        );
    }
    let never = EstimatorScript {
        ready: Readiness::Never,
        ..estimating(0x100, Signal::Constant([0; 4]))
    };
    assert_eq!(
        total(never, crate::wait::Seen::NotReady),
        (Err(PhyFault), never_ready(WaitSite::RxIqGain))
    );
}

/// `phy_rxiq_get_mis`: one estimate at its control, the four signal words
/// read once it is ready and before its disable, the corrections of the
/// ROM's arithmetic; one that never reads ready reads none.
#[test]
fn the_mismatch_reads_its_words_after_ready_and_before_its_disable() {
    let at = |words| estimating(0, Signal::Constant(words));
    for (script, ready, expected) in [
        (at(A), true, Ok([3, 2])),
        // At exponent 14 each word is `>> 12`: the low twelve bits of
        // 0x3fff go, and I against Q is 3 against 1, not 0x3fff against
        // 0x1000.
        (at([0x3fff, 0, 0, 0x1000]), true, Ok([0, 0])),
        // The gain's quotient is `(512 × 128 - 1) × 0x200 / 512²` = 127,
        // the largest byte: halved and rounded, 64.
        (at(words(320, 1)), true, Ok([64, 1])),
        (
            EstimatorScript {
                ready: Readiness::Never,
                ..estimating(0, Signal::Constant(A))
            },
            false,
            Err(PhyFault),
        ),
    ] {
        let (result, record) = same(
            || models(script),
            |counter, hardware, record| {
                rx_iq_mismatch::<_>(counter, hardware, 0x4000, 14, record, WaitSite::RxIqGain)
            },
            |counter, hardware| {
                let _ended = vendor_mismatch(
                    counter,
                    hardware,
                    0x4000,
                    if ready {
                        crate::wait::Seen::Ready
                    } else {
                        crate::wait::Seen::NotReady
                    },
                );
            },
        );
        assert_eq!(result, expected, "{script:?}");
        assert_eq!(
            record.last_cause(),
            (!ready).then_some((WaitSite::RxIqGain, crate::record::Cause::EstimatorReady)),
            "{script:?}"
        );
    }
}

/// `phy_rxiq_cover_mg_mp`: the estimator's control `1 << exponent` in 16
/// bits; two passes of the bounded coefficients written, gain then phase,
/// and the mismatch measured, the gain moved by its correction and the
/// phase against its own; the final bounded pair written last.
#[test]
fn the_cover_writes_bounded_coefficients_around_two_mismatches() {
    let cover = |signal, exponent, control, writes: Cover| {
        same(
            || models(estimating(0, signal)),
            |counter, hardware, record| {
                rx_iq_cover::<_>(
                    counter,
                    hardware,
                    PhyRxIqCoverRequest { exponent },
                    record,
                    WaitSite::RxIqGain,
                )
            },
            |counter, hardware| {
                assert!(vendor_cover(
                    counter,
                    hardware,
                    control,
                    writes,
                    crate::wait::Seen::Ready
                ));
            },
        )
    };
    let outcome = |gain, phase| (Ok(PhyRxIqCoverOutcome { gain, phase }), PhyRecord::CLEAN);
    // The field holds the low fifteen bits: `1 << 15` writes zero. The
    // corrections are ratios of the words: every exponent's shift gives
    // the same.
    for (exponent, control) in [(13, 0x2000), (14, 0x4000), (15, 0)] {
        assert_eq!(
            cover(Signal::Constant(A), exponent, control, COVER_A),
            outcome(6, -4),
            "{exponent}"
        );
    }
    // Corrections 38 and 46: the second pass's gain is bounded to 31 as it
    // is written, the final phase to -63.
    assert_eq!(
        cover(
            Signal::Constant(words(296, 40)),
            14,
            0x4000,
            [(0, 0), (31, -46), (31, -63)]
        ),
        outcome(31, -63)
    );
    // Corrections -41 and -33, the bounds from below and above.
    assert_eq!(
        cover(
            Signal::Constant(words(216, -40)),
            14,
            0x4000,
            [(0, 0), (-31, 33), (-31, 63)]
        ),
        outcome(-31, 63)
    );
}

/// `phy_rfcal_rxiq`: the calibration mode first, then the ROM's power
/// control tone, the cover inside it, the ROM's stop; a cover's fault
/// stops the tone all the same.
#[test]
fn the_rf_calibration_runs_the_cover_inside_the_tone() {
    let request = PhyRxIqRfCalibrationRequest {
        selector: crate::hardware::ToneSelector::Calibration,
        attenuation: 0x30,
        exponent: 14,
    };
    for (ready, expected) in [(true, Ok([6, -4])), (false, Err(PhyFault))] {
        let (result, record) = same(
            || {
                models(EstimatorScript {
                    ready: if ready {
                        Readiness::After(0)
                    } else {
                        Readiness::Never
                    },
                    ..estimating(0, Signal::Constant(A))
                })
            },
            |counter, hardware, record| {
                rx_iq_rf_calibration::<_>(counter, hardware, request, record, WaitSite::RxIqGain)
            },
            |counter, hardware| {
                let _ended = vendor_rf_calibration(
                    counter,
                    hardware,
                    0x30,
                    COVER_A,
                    if ready {
                        crate::wait::Seen::Ready
                    } else {
                        crate::wait::Seen::NotReady
                    },
                );
            },
        );
        assert_eq!(
            result.map(|outcome| (outcome.request, outcome.coefficient)),
            expected.map(|coefficient| (request, coefficient)),
            "{ready}"
        );
        assert_eq!(
            record.last_cause(),
            (!ready).then_some((WaitSite::RxIqGain, crate::record::Cause::EstimatorReady)),
            "{ready}"
        );
    }
}

/// `phy_get_rfcal_rxiq_data`: up to four RF calibrations at exponent 14
/// and the request's attenuation; two in a row within one of each other
/// (a difference of 1, not of 2) end it with their rounded mean;
/// otherwise the four's rounded mean, packed gain over phase.
#[test]
fn the_data_ends_at_two_calibrations_within_one_or_at_four() {
    const B: Cover = [(0, 0), (5, -2), (10, -4)];
    let dip = |low, from, count| Signal::Dip {
        words: A,
        low,
        from,
        count,
    };
    // Each signal, the covers the vendor writes, and the data's gain,
    // phase, attempts and convergence.
    type Case = (Signal, &'static [Cover], (i8, i8, u8, bool));
    let cases: [Case; 9] = [
        // (6, -4) twice.
        (Signal::Constant(A), &[COVER_A, COVER_A], (6, -4, 2, true)),
        // (6, -4), then (7, -4): the gain within one; (13 + 1) >> 1.
        (
            dip(words(260, 2), 3, 1),
            &[COVER_A, [(0, 0), (3, -2), (7, -4)]],
            (7, -4, 2, true),
        ),
        // (6, -4), then (6, -5): the phase within one; (-9 + 1) >> 1.
        (
            dip(words(259, 3), 3, 1),
            &[COVER_A, [(0, 0), (3, -2), (6, -5)]],
            (6, -4, 2, true),
        ),
        // (6, -4), (8, -4), (6, -4), (6, -4): a gain two apart goes on.
        (
            dip(words(261, 2), 3, 1),
            &[COVER_A, [(0, 0), (3, -2), (8, -4)], COVER_A, COVER_A],
            (6, -4, 4, true),
        ),
        // (6, -4), (6, -6), (6, -4), (6, -4): a phase two apart too.
        (
            dip(words(259, 4), 3, 1),
            &[COVER_A, [(0, 0), (3, -2), (6, -6)], COVER_A, COVER_A],
            (6, -4, 4, true),
        ),
        // (6, -4), (10, -4) in turn: (32 + 2) >> 2 and (-16 + 2) >> 2.
        (
            Signal::InPairs(A, words(261, 2)),
            &[COVER_A, B, COVER_A, B],
            (8, -4, 4, false),
        ),
        // (0, 0) twice: the first calibration is never near the zero before
        // it; the second is.
        (
            Signal::Constant(words(256, 0)),
            &[[(0, 0); 3], [(0, 0); 3]],
            (0, 0, 2, true),
        ),
        // (6, -4), (10, -4), (8, -4), (6, -4): the gains' sum 30 rounds up
        // at the half, (30 + 2) >> 2.
        (
            dip(words(261, 2), 2, 3),
            &[COVER_A, B, [(0, 0), (5, -2), (8, -4)], COVER_A],
            (8, -4, 4, false),
        ),
        // (6, -4), (10, -8), (8, -6), (6, -4): the phases' sum -22 rounds
        // at the half, (-22 + 2) >> 2.
        (
            dip(words(261, 4), 2, 3),
            &[
                COVER_A,
                [(0, 0), (5, -4), (10, -8)],
                [(0, 0), (5, -4), (8, -6)],
                COVER_A,
            ],
            (8, -5, 4, false),
        ),
    ];
    for (signal, covers, (gain, phase, attempts, converged)) in cases {
        let ran = same(
            || models(estimating(0, signal)),
            |counter, hardware, record| {
                rx_iq_data::<_>(
                    counter,
                    hardware,
                    PhyRxIqDataRequest {
                        selector: crate::hardware::ToneSelector::Calibration,
                        attenuation: 0x24,
                    },
                    record,
                    WaitSite::RxIqGain,
                )
            },
            |counter, hardware| assert!(vendor_data(counter, hardware, 0x24, covers)),
        );
        assert_eq!(
            ran,
            (
                Ok(PhyRxIqDataOutcome {
                    coefficient: (u16::from(gain.cast_unsigned()) << 8)
                        | u16::from(phase.cast_unsigned()),
                    gain,
                    phase,
                    attempts,
                    converged: if converged {
                        crate::rx::gain_calibration::Convergence::Converged
                    } else {
                        crate::rx::gain_calibration::Convergence::Limited
                    },
                }),
                PhyRecord::CLEAN
            ),
            "{signal:?}"
        );
    }
}

/// The search over `script` with the D-codes `dcode` and the loopback
/// word `loopback`, against the vendor's as `search` says.
fn searched(
    script: EstimatorScript,
    dcode: [u8; 2],
    loopback: u16,
    search: Search,
) -> (Result<PhyRxIqGainOutcome, PhyFault>, PhyRecord) {
    same(
        || models(script),
        |counter, hardware, record| {
            rx_iq_gain::<_>(
                counter,
                hardware,
                PhyRxIqGainParameters {
                    channel_6_dcode: dcode,
                    loopback_tx_iq: loopback,
                },
                record,
            )
        },
        |counter, hardware| {
            assert!(vendor_search(
                counter,
                hardware,
                search,
                crate::wait::Seen::Ready
            ))
        },
    )
}

/// The search's outcome over [`ONE_PASS`]'s data at `attenuation` and
/// `baseband`, its DC offset's configuration `dco`.
fn found(attenuation: u8, baseband: u8, dco: [u32; 2]) -> PhyRxIqGainOutcome {
    PhyRxIqGainOutcome {
        coefficient: 0x06fc,
        attenuation,
        baseband_gain: baseband,
        dco_configuration: dco,
        rf_attempts: 2,
    }
}

/// `phy_set_rx_gain_cal_iq_new(0, …)`: the window's power is above 0xfff
/// and at most 0x20000. Inside it one pass; below it a second pass 0x18
/// lower; above it a second pass at the baseband gain zero. A second
/// measurement outside the window moves the gain or the attenuation once
/// more, and the loopback's gains and the DC offset are set again before
/// the data (SOURCE: libphy `phy_set_rx_gain_cal_iq_new` +0x188..+0x1e0).
/// The first pass alone writes channel six's D-codes and the loopback TX
/// coefficient; the data follows at the search's attenuation.
#[test]
fn the_gain_search_takes_one_pass_inside_its_window_and_two_outside() {
    const DCO: [u32; 2] = [0x0100_0100, 0];
    for (accumulator, passes, last, attenuation, baseband) in [
        // 0xfff: below twice, the attenuation lowered after each.
        (
            0x0007_ff80,
            &[pass(0x20, 0x30), pass(0x20, 0x18)][..],
            Some(pass(0x20, 0)),
            0,
            0x20,
        ),
        // 0x1000.
        (0x0008_0000, &[pass(0x20, 0x30)][..], None, 0x30, 0x20),
        // 0x20000.
        (0x0100_0000, &[pass(0x20, 0x30)][..], None, 0x30, 0x20),
        // 0x20001: above twice, the baseband gain dropped, then the
        // attenuation raised.
        (
            0x0100_0080,
            &[pass(0x20, 0x30), pass(0, 0x30)][..],
            Some(pass(0, 0x48)),
            0x48,
            0,
        ),
    ] {
        let passes: &'static [Pass] = passes.to_vec().leak();
        assert_eq!(
            searched(
                estimating(accumulator, Signal::Constant(A)),
                [0x21, 0x1e],
                LOOPBACK,
                Search {
                    passes,
                    last,
                    attenuation,
                    ..ONE_PASS
                },
            ),
            (Ok(found(attenuation, baseband, DCO)), PhyRecord::CLEAN),
            "{accumulator:#x}"
        );
    }
    // A zero D-code writes neither.
    assert_eq!(
        searched(
            estimating(0x0008_0000, Signal::Constant(A)),
            [0x21, 0],
            LOOPBACK,
            Search {
                dcodes: None,
                ..ONE_PASS
            },
        ),
        (Ok(found(0x30, 0x20, DCO)), PhyRecord::CLEAN)
    );
}

/// `phy_set_lb_txiq_new`: the loopback word's two fields written as they
/// are, the gain then the phase, before the first tone, with no analog
/// bus read anywhere in the search.
#[test]
fn the_gain_search_writes_the_loopback_word_and_reads_no_d_code() {
    for (word, loopback) in [
        (LOOPBACK, (20, 53)),
        // 0x3b is -5, 0x45 is -59.
        ((0x3b << 7) | 0x45, (-5, -59)),
    ] {
        let (result, record) = searched(
            estimating(0x0008_0000, Signal::Constant(A)),
            [0x21, 0x1e],
            word,
            Search {
                loopback,
                ..ONE_PASS
            },
        );
        assert!(result.is_ok(), "{word:#x}");
        assert_eq!(record, PhyRecord::CLEAN);
    }
}

/// The search's DC offset begins at I and Q 0x100, the second pass's
/// begins where the first pass's ended and the one after the second
/// measurement where the second's ended: an I and a Q of
/// `(0x004e_2500 >> 6) / 0xfa1` = 20 and -20, outside the offset's
/// threshold, move I down and Q up by 20 for twelve rounds.
#[test]
fn the_gain_search_carries_its_dc_offset_into_its_second_pass() {
    fn rounds([i, q]: [u16; 2]) -> &'static [[u16; 2]] {
        (0..12_u16)
            .map(|round| [i.wrapping_sub(20 * round), q.wrapping_add(20 * round)])
            .collect::<Vec<_>>()
            .leak()
    }
    let script = EstimatorScript {
        accumulators: Accumulators::Constant([0x004e_2500, -0x004e_2500, 0x0007_ff80]),
        ..estimating(0, Signal::Constant(A))
    };
    let first = Pass {
        dc_offset: [0x100, 0x100],
        rounds: rounds([0x100, 0x100]),
        ..pass(0x20, 0x30)
    };
    // 256 - 240 and 256 + 240.
    let second = Pass {
        dc_offset: [16, 496],
        rounds: rounds([16, 496]),
        ..pass(0x20, 0x18)
    };
    // 16 - 240 and 496 + 240, after the second measurement.
    let last = Pass {
        dc_offset: [16_u16.wrapping_sub(240), 736],
        rounds: rounds([16_u16.wrapping_sub(240), 736]),
        ..pass(0x20, 0)
    };
    let (result, record) = searched(
        script,
        [0x21, 0x1e],
        LOOPBACK,
        Search {
            passes: [first, second].to_vec().leak(),
            last: Some(last),
            attenuation: 0,
            ..ONE_PASS
        },
    );
    assert_eq!(
        result.map(|outcome| (outcome.attenuation, outcome.rf_attempts)),
        Ok((0, 2))
    );
    assert_eq!(record, PhyRecord::CLEAN);
}

/// `phy_rxiq_cal_init(0, …, 0)`: the frequency 0x985, the TX
/// capacitance's third byte with its two top bits; the root's status, the
/// receive path, the loopback, the correction mode around the search;
/// then the loopback off, the transmit path's five forces, PBUS's work
/// mode. The search's coefficient 0x06fc is converted: bits 8 to 13 down
/// to 7 to 12 over the low seven.
#[test]
fn the_root_nests_its_levels_and_converts_its_coefficient() {
    let (result, record) = rooted(
        || models(estimating(0x0080_0000, Signal::Constant(A))),
        root_parameters(),
        0xd3,
        ONE_PASS,
        crate::wait::Seen::Ready,
    );
    assert_eq!(result, Ok(0x037c));
    assert_eq!(record, PhyRecord::CLEAN);
}

/// The RX root's TX capacitance byte carries its two top bits set,
/// whatever the parameter's third byte holds there.
#[test]
fn the_root_s_capacitance_byte_sets_its_two_top_bits() {
    let mut parameters = root_parameters();
    parameters.capacitance[2] = 0x93;
    let (result, _) = rooted(
        || models(estimating(0x0080_0000, Signal::Constant(A))),
        parameters,
        0xd3,
        ONE_PASS,
        crate::wait::Seen::Ready,
    );
    assert!(result.is_ok());
}

/// A fault ends the root where it happened and takes every level down in
/// the vendor's order: each force test stuck from each of the run's, each
/// analog command stuck from each of the run's, or the first estimate
/// never ready. The record's last is the frequency's before any level, the
/// capacitance's byte's before the levels, then the take-down's: the
/// transmit path's last force for PBUS, the loopback's field for the
/// analog bus, the DC offset's estimate for the estimator.
#[test]
fn every_fault_of_the_root_takes_its_levels_down() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
    let script = estimating(0x0080_0000, Signal::Constant(A));
    let clean = || models(script);
    // The clean run's commands; the frequency's analog commands alone.
    let mut log = oer_portable_machine_model::JournalLog::new(clean());
    let (result, _) = runs::journalled(&mut log, |counter, hardware, record| {
        rx_iq_init::<_, _>(counter, hardware, &root_parameters(), record)
    });
    assert!(result.is_ok());
    let (forces, commands) = (
        log.answers().fe.pbus.commands(),
        log.answers().analog.commands(),
    );
    let mut log = oer_portable_machine_model::JournalLog::new(clean());
    let _frequency = runs::journalled(&mut log, |counter, hardware, record| {
        crate::analog::rfpll::set_table_frequency::<_>(
            counter,
            hardware,
            crate::analog::rfpll::table_frequency!(0x985),
            record,
            WaitSite::RxIqInitFrequency,
        )
    });
    let frequency = log.answers().analog.commands();
    // The receive path's seven and the transmit path's five; the search's
    // nine a pass and the DC offset's four and a round's two.
    assert_eq!(forces, 7 + 7 + 4 + 2 + 2 + 5);
    for stuck in 0..forces {
        let (result, record) = rooted(
            || {
                let mut devices = clean();
                devices.fe.pbus = Pbus::new(PbusScript::StuckFrom(stuck));
                devices
            },
            root_parameters(),
            0xd3,
            ONE_PASS,
            crate::wait::Seen::Ready,
        );
        assert_eq!(result.map(|_| ()), Err(PhyFault), "{stuck}");
        assert_eq!(
            record.last().map(|last| last.site),
            Some(WaitSite::RxIqInit),
            "{stuck}"
        );
    }
    for stuck in 0..commands {
        let (result, record) = rooted(
            || {
                let mut devices = clean();
                devices.analog = AnalogMaster::new(
                    HostScript::StuckFrom(stuck),
                    CountedSpace::new(synthesizer as fn(Address, u32) -> Option<u8>),
                );
                devices
            },
            root_parameters(),
            0xd3,
            ONE_PASS,
            crate::wait::Seen::Ready,
        );
        assert!(result.is_err(), "{stuck}");
        let site = if stuck < frequency {
            WaitSite::RxIqInitFrequency
        } else if stuck == frequency {
            WaitSite::RxIqInit
        } else {
            WaitSite::RxIqLoopback
        };
        assert_eq!(record.last().map(|last| last.site), Some(site), "{stuck}");
    }
    let (result, record) = rooted(
        || {
            models(EstimatorScript {
                ready: Readiness::Never,
                ..script
            })
        },
        root_parameters(),
        0xd3,
        ONE_PASS,
        crate::wait::Seen::NotReady,
    );
    assert_eq!(result.map(|_| ()), Err(PhyFault));
    assert_eq!(record, never_ready(WaitSite::RxDcOffset));
    // The set-up's loopback alone refused: its first command's completion
    // runs out (the ordinal names the transaction whose completion runs
    // out), the take-down's loopback ends; the record keeps the loopback
    // field's site, the set-up's.
    let (result, record) = rooted(
        || {
            let mut devices = clean();
            devices.analog = AnalogMaster::new(
                HostScript::BusyAfter {
                    commands: std::vec![frequency + 1].leak(),
                    // Past the completion's window (from 22 µs on), and
                    // over within the take-down's first command's wait for
                    // idle (up to 42 µs).
                    busy: oer_portable_time_values::Duration::from_micros(30),
                },
                CountedSpace::new(synthesizer as fn(Address, u32) -> Option<u8>),
            );
            devices
        },
        root_parameters(),
        0xd3,
        ONE_PASS,
        crate::wait::Seen::Ready,
    );
    assert!(result.is_err());
    assert_eq!(
        (record.count(), record.last().map(|last| last.site)),
        (1, Some(WaitSite::RxIqLoopback))
    );
    // The take-down goes on past every fault: the loopback's last analog
    // command stuck alone is one wait at the loopback's field; with every
    // transmit path's force after it stuck too, the forces run and each is
    // recorded after it, the answer still a fault.
    let loopback = |pbus: PbusScript| {
        let (result, record) = rooted(
            || {
                let mut devices = clean();
                devices.analog = AnalogMaster::new(
                    HostScript::StuckFrom(commands - 1),
                    CountedSpace::new(synthesizer as fn(Address, u32) -> Option<u8>),
                );
                devices.fe.pbus = Pbus::new(pbus);
                devices
            },
            root_parameters(),
            0xd3,
            ONE_PASS,
            crate::wait::Seen::Ready,
        );
        (result.map(|_| ()), record)
    };
    let (alone, record) = loopback(PbusScript::Idle(
        oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle::AtFirstRead,
    ));
    assert_eq!(alone, Err(PhyFault));
    assert_eq!(record.count(), 1);
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::RxIqLoopback, crate::record::Cause::AnalogBus))
    );
    let (with_forces, record) = loopback(PbusScript::StuckFrom(forces - 5));
    assert_eq!(with_forces, Err(PhyFault));
    assert!(record.count() > 1, "{record:?}");
    assert_eq!(
        record.last_cause(),
        Some((WaitSite::RxIqInit, crate::record::Cause::Pbus))
    );
}

/// A fault of the search ends it where it happened, against the vendor's,
/// and the record keeps its site: each of the first pass's force tests
/// stuck, the loopback's gain and the tone's at the search's site, the DC
/// offset's at the offset's.
#[test]
fn every_force_fault_of_the_search_keeps_its_site() {
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
    // The loopback's gain seven, the DC offset's four and its round's two,
    // the tone's two.
    for stuck in 0..15 {
        let (result, record) = same(
            || {
                let mut devices = models(estimating(0x0008_0000, Signal::Constant(A)));
                devices.fe.pbus = Pbus::new(PbusScript::StuckFrom(stuck));
                devices
            },
            |counter, hardware, record| {
                rx_iq_gain::<_>(
                    counter,
                    hardware,
                    PhyRxIqGainParameters {
                        channel_6_dcode: [0x21, 0x1e],
                        loopback_tx_iq: LOOPBACK,
                    },
                    record,
                )
            },
            |counter, hardware| {
                assert!(!vendor_search(
                    counter,
                    hardware,
                    ONE_PASS,
                    crate::wait::Seen::Ready
                ));
            },
        );
        assert_eq!(result.map(|_| ()), Err(PhyFault), "{stuck}");
        let site = if (7..13).contains(&stuck) {
            WaitSite::RxDcOffset
        } else {
            WaitSite::RxIqGain
        };
        assert_eq!(
            record.last_cause(),
            Some((site, crate::record::Cause::Pbus)),
            "{stuck}"
        );
    }
}

/// Each procedure's declared longest run against a run that spins long:
/// every estimate ready at its poll's last read, every force test idle at
/// its window's last read, every search taking its most passes; and each
/// IQ bound's sum.
mod bounds {
    use super::*;
    use crate::rx::iq::{
        RX_IQ_COVER_BOUND, RX_IQ_DATA_BOUND, RX_IQ_ESTIMATE_BOUND, RX_IQ_GAIN_BOUND,
        RX_IQ_INIT_BOUND, RX_IQ_RF_CALIBRATION_BOUND,
    };
    use crate::target_port::journal_tests::transmit::bounds::{slow_pbus, spun};

    /// The models of a long run: estimates ready at their poll's last
    /// read, the power above the window and the signal moving, so the
    /// search takes both its passes and the data its four attempts; force
    /// tests idle at their window's last read.
    fn slow() -> PhyDevices<AsWritten, Space> {
        let mut devices = models(EstimatorScript {
            ready: Readiness::After(crate::calibration::estimator::READINESS_POLL.samples() - 1),
            accumulators: Accumulators::Constant([0, 0, 0x0200_0000]),
            ..estimating(0, Signal::InPairs(A, words(261, 2)))
        });
        devices.fe.pbus =
            oer_soc_espressif_esp32s31_testing_models::phy::pbus::Pbus::new(slow_pbus());
        devices
    }

    #[test]
    fn the_rx_iq_s_procedures_spin_within_their_bounds() {
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_total_power::<_>(counter, registers, 0x3ff, record, WaitSite::RxIqGain)
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_ESTIMATE_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_cover::<_>(
                counter,
                registers,
                PhyRxIqCoverRequest { exponent: 14 },
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_COVER_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_rf_calibration::<_>(
                counter,
                registers,
                PhyRxIqRfCalibrationRequest {
                    selector: crate::hardware::ToneSelector::Calibration,
                    attenuation: 0x30,
                    exponent: 14,
                },
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= RX_IQ_RF_CALIBRATION_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_data::<_>(
                counter,
                registers,
                PhyRxIqDataRequest {
                    selector: crate::hardware::ToneSelector::Calibration,
                    attenuation: 0x30,
                },
                record,
                WaitSite::RxIqGain,
            )
        });
        assert!(
            matches!(result, Ok(PhyRxIqDataOutcome { attempts: 4, .. })),
            "{result:?}"
        );
        assert!(micros <= RX_IQ_DATA_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_gain::<_>(
                counter,
                registers,
                PhyRxIqGainParameters {
                    channel_6_dcode: [0x21, 0x1e],
                    loopback_tx_iq: LOOPBACK,
                },
                record,
            )
        });
        assert!(
            matches!(
                result,
                Ok(PhyRxIqGainOutcome {
                    baseband_gain: 0,
                    ..
                })
            ),
            "{result:?}"
        );
        assert!(micros <= RX_IQ_GAIN_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            rx_iq_init::<_, _>(counter, registers, &root_parameters(), record)
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= RX_IQ_INIT_BOUND.as_micros(), "{micros}");
    }

    /// Each declared IQ bound is its exact sum, written out from the counts
    /// it names: a force test's 20 µs, a bus command's two observation
    /// settles of 20 µs, a field write's four, a tone conversion's
    /// 1 + 2 + 39; the estimate's, the RX DC offset's, the frequency's and
    /// the temperature's bounds as their own modules declare them.
    #[test]
    fn each_iq_bound_is_its_exact_sum() {
        use crate::tx::iq::{
            TX_IQ_CALIBRATION_BOUND, TX_IQ_COVER_BOUND, TX_IQ_INIT_BOUND, TX_IQ_LINEAR_POWER_BOUND,
            TX_IQ_LOOPBACK_BOUND, TX_IQ_MIS_POWER_BOUND,
        };
        let micros = |bound: oer_portable_time_values::Duration| bound.as_micros();
        let tone = 1 + 2 + 39;
        let command = 2 * 20;
        let field = 4 * 20;
        let estimate = micros(crate::calibration::estimator::DC_IQ_BOUND);
        let dco = micros(crate::rx::dc_offset::RX_DCO_BOUND);
        let frequency = micros(crate::analog::rfpll::SET_FREQUENCY_BOUND);
        let temperature = micros(crate::analog::temperature::TEMPERATURE_BOUND);
        // Two passes of two conversions; each polarity's 2 µs and linear
        // power; seven iterations of two mismatch powers.
        let linear = 2 * 2 * tone;
        assert_eq!(micros(TX_IQ_LINEAR_POWER_BOUND), linear);
        let mismatch = 2 * (2 + linear);
        assert_eq!(micros(TX_IQ_MIS_POWER_BOUND), mismatch);
        let cover = 7 * 2 * mismatch;
        assert_eq!(micros(TX_IQ_COVER_BOUND), cover);
        assert_eq!(micros(TX_IQ_LOOPBACK_BOUND), field);
        // The longer entry: the environment's fifteen force tests and the
        // four DCO points again, not the loopback's seven; the exit's seven
        // and the work mode's 1 + 2; the loopback's two ends; the search's
        // six iterations of the tone's 2 µs and two conversions; the cover.
        let calibration = (15 + 4) * 20 + (7 * 20 + 1 + 2) + 2 * field + 6 * (2 + 2 * tone) + cover;
        assert_eq!(micros(TX_IQ_CALIBRATION_BOUND), calibration);
        // The frequency, three byte writes and three field reads, both
        // phases and the temperature.
        assert_eq!(
            micros(TX_IQ_INIT_BOUND),
            frequency + 6 * command + 2 * calibration + temperature
        );
        assert_eq!(micros(RX_IQ_ESTIMATE_BOUND), estimate);
        let cover = 2 * estimate;
        assert_eq!(micros(RX_IQ_COVER_BOUND), cover);
        assert_eq!(micros(RX_IQ_RF_CALIBRATION_BOUND), cover);
        let data = 4 * cover;
        assert_eq!(micros(RX_IQ_DATA_BOUND), data);
        // Two passes of nine force tests, the DC offset and the power's
        // estimate; the first pass's two D-code writes; the data.
        let gain = 2 * (9 * 20 + dco + estimate) + 2 * command + data;
        assert_eq!(micros(RX_IQ_GAIN_BOUND), gain);
        // The frequency, the capacitance's byte, seven RX-on and five
        // TX-off force tests, the loopback's two ends, the search and the
        // work mode's 1 + 2.
        assert_eq!(
            micros(RX_IQ_INIT_BOUND),
            frequency + command + (7 + 5) * 20 + 2 * field + gain + 1 + 2
        );
    }
}
