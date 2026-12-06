//! The RX gain's calibration and publication, whole, on two runs over the
//! devices' models: the procedure and the vendor's `phy_set_rx_gain_table`
//! written out as HAL operations with literal values and settles.

use super::*;
use crate::calibration::baseband::PhyRxGainMemoryParameters;
use crate::rx::{
    gain::{PhyRxGainInitOutcome, PhyRxGainInitParameters},
    gain_calibration::{PhyRxGainDcParameters, PhyRxGainTables},
};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use oer_chips_esp32s31_hal::radio::phy::devices::{FrequencyReadiness, Published};

mod memory;

/// The receive path value of the runs, as the DC parameters and the gain
/// memory's both give it.
const PATH: u8 = 0xbf;

/// The parameters of the whole graph: the DC search and the publication.
const WHOLE: PhyRxGainInitParameters = PhyRxGainInitParameters {
    dc_calibrated: false,
    tables_initialized: false,
    dc: PhyRxGainDcParameters {
        crystal_selector: 0,
        pbus_rx_path_value: PATH,
        rx_saturation_detected: false,
    },
    memory: PhyRxGainMemoryParameters {
        parameter_002: PATH,
        wifi_auxiliary: 3,
    },
};

/// The tables of a calibration whose every search ends at its initial
/// codes: every pair the DCO's unset code.
const UNSET: PhyRxGainTables = PhyRxGainTables {
    wifi_index_dc: [[0x100; 2]; 8],
    wifi_fine_dc: [[0x100; 2]; 5],
    shared_index_dc: [[0x100; 2]; 11],
};

/// What the estimator measures at every estimate (made up for a test).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Receiver {
    /// No offset under a small power: every minimum ends at its first
    /// estimate, every search converges at its first round.
    Quiet,
    /// No offset under a power above every threshold: every minimum takes
    /// its eight estimates, no search converges, each runs its rounds out.
    Loud,
}

impl Receiver {
    const fn accumulators(self) -> [i32; 3] {
        match self {
            Self::Quiet => [0, 0, 0x40],
            Self::Loud => [0, 0, 0x7fff_ffff],
        }
    }

    /// The estimates of each minimum.
    const fn estimates(self) -> u32 {
        match self {
            Self::Quiet => 1,
            Self::Loud => 8,
        }
    }

    /// The rounds of a baseband search and of a radio search.
    const fn rounds(self) -> (u32, u32) {
        match self {
            Self::Quiet => (1, 1),
            Self::Loud => (12, 8),
        }
    }
}

/// Tables a state lends before the procedure runs (made up for a test):
/// one fine pair, one index pair for both banks. A calibration starts
/// from cleared tables and does not read them; a publication alone writes
/// them.
const LENT: PhyRxGainTables = PhyRxGainTables {
    wifi_index_dc: [[0x111; 2]; 8],
    wifi_fine_dc: [[0x122; 2]; 5],
    shared_index_dc: [[0x111; 2]; 11],
};

/// The models: PBUS idle at once, the estimator ready at once and
/// measuring as `receiver` says.
fn models(receiver: Receiver) -> Devices {
    faulty(receiver, Fault::None)
}

/// Where a run's hardware fails (made up for a test).
#[derive(Clone, Copy, Debug)]
enum Fault {
    None,
    /// PBUS busy from its force test this many into the run.
    Pbus(usize),
    /// The estimator ready for the run's first this many estimates, then
    /// never.
    Estimator(u32),
    /// The table frequency ready after this many reads, or never.
    Frequency(FrequencyReadiness),
    /// The analog hosts busy from their command this many into the run.
    Analog(usize),
    /// The analog hosts busy for 30 µs, longer than a command's 20 µs
    /// wait, after each of these commands, idle again after it.
    AnalogBusy(&'static [usize]),
    /// PBUS's BB group's results reading these (made up for a test: what
    /// its paths carry is the receiver's).
    Results([u16; 2]),
}

/// The models of [`models`] but for `fault`.
fn faulty(receiver: Receiver, fault: Fault) -> Devices {
    use oer_chips_esp32s31_hal::radio::phy::devices::{
        AnalogAsWritten, AnalogMaster, FrequencySynthesizer, HostScript,
    };
    let mut devices = devices(EstimatorScript {
        ready: match fault {
            Fault::Estimator(ready) => Readiness::For(ready),
            _ => Readiness::After(0),
        },
        activity: Activity::First(0),
        accumulators: Accumulators::Constant(receiver.accumulators()),
        signal: Signal::Constant([0; 4]),
    });
    devices.frequency = FrequencySynthesizer::with_readiness(
        0,
        match fault {
            Fault::Frequency(ready) => ready,
            _ => FrequencyReadiness::After(0),
        },
    );
    match fault {
        Fault::Pbus(stuck) => devices.pbus = Pbus::new(PbusScript::StuckFrom(stuck)),
        Fault::Analog(stuck) => {
            devices.analog =
                AnalogMaster::new(HostScript::StuckFrom(stuck), AnalogAsWritten::new(0));
        }
        Fault::AnalogBusy(commands) => {
            devices.analog = AnalogMaster::new(
                HostScript::BusyAfter {
                    commands,
                    busy: oer_portable_time::Duration::from_micros(30),
                },
                AnalogAsWritten::new(0),
            );
        }
        Fault::Results(results) => {
            devices.pbus =
                Pbus::with_bb_results(PbusScript::Idle(HostIdle::AtFirstRead), Some(results));
        }
        Fault::None | Fault::Estimator(_) | Fault::Frequency(_) => {}
    }
    devices
}

/// The receive paths forced on: `rx_on`'s seven, the last path's value
/// `path`.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE (`phy_rxdc_cal_set`,
/// `phy_wr_rx_gain_mem_new`).
const fn rx_on(path: u8) -> [(Selector, PbusPath, u16); 7] {
    [
        (RftxA, First, 0),
        (RftxA, Second, 1),
        (RftxB, First, 0),
        (Rfrx, First, 0x40),
        (Rfrx, Second, path as u16),
        (Bb, First, 0x189),
        (Bb, Second, 0),
    ]
}

/// The receive paths forced off by `phy_rxdc_cal_clear`.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE (`phy_rxdc_cal_clear`).
const RX_OFF: [(Selector, PbusPath, u16); 3] = [(Rfrx, First, 0), (Bb, First, 0), (Bb, Second, 0)];

/// Each gain's value at the receiver's first path, as
/// `phy_pbus_set_rxgain` forces it: the Wi-Fi bank's eight, the shared
/// bank's eleven. The second-path value is the receive path's, the
/// baseband's second path 0 at every gain.
///
/// SOURCE: ROM_REV0_PHY_FORCE_RX_GAIN, BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE
/// (the gain tables of `phy_rx_cal.o`).
const WIFI_GAINS: [u16; 8] = [0x40, 0x41, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x7f];
const SHARED_GAINS: [u16; 11] = [
    0x40, 0x41, 0x42, 0x43, 0x6e, 0x78, 0x79, 0x7b, 0x7f, 0x7f, 0x7f,
];

/// The shared bank's mixer value at each gain: the receive path's high
/// five bits and `phy_bt_rx_mx_dgain`'s gain, 0 to the ninth, 4, then 7.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE (`phy_bt_rx_mx_dgain`).
const SHARED_MIXERS: [u16; 11] = [
    0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xb8, 0xbc, 0xbf,
];

/// The fine codes of `phy_rxdc_fine_cal`.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE (`phy_rxdc_fine_cal`).
const FINE: [u16; 5] = [0x00, 0x20, 0x30, 0x38, 0x3c];

/// The vendor's run so far: `Err` once an operation of it ran out.
type Run = Result<(), ()>;

/// The vendor's force tests of `forces` in order, ending at the first
/// that runs out.
fn forced<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
) -> Run {
    for &(selector, path, value) in forces {
        vendor_force(counter, hardware, selector, path, value)?;
    }
    Ok(())
}

/// The vendor's force tests of `forces` in order, each made whatever the
/// others did, as a take-down makes them: whether all ended.
fn forced_each<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
) -> Run {
    let mut run = Ok(());
    for &(selector, path, value) in forces {
        run = run.and(vendor_force(counter, hardware, selector, path, value));
    }
    run
}

/// PBUS's work mode, with its pulse when the mode's write asks for it.
///
/// SOURCE: ROM_REV0_PHY_PBUS (`phy_pbus_work_mode`).
fn work_mode<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
    use oer_chips_esp32s31_hal::radio::phy::{agc, pbus};
    if oer_chips_family_radio_phy::pbus::configure_work_mode(&mut pbus::port(hardware)) {
        settle(counter, 1);
        agc::configure_pbus_work_mode_pulse(hardware);
        settle(counter, 2);
        agc::clear_pbus_work_mode_pulse(hardware);
    }
}

/// The shared calibration's enable written `value`, its bus waits 20 µs
/// each, ours.
fn shared_field<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    value: u8,
) -> Run {
    use crate::analog::i2c::analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE as FIELD;
    use oer_chips_esp32s31_hal::{
        peripherals::analog_bus::{self, routed_field},
        radio::phy::registers::analog_master,
    };
    analog_bus::write_field(
        analog_master(hardware),
        routed_field(FIELD)
            .expect("a host serves it")
            .place(value)
            .expect("within the field"),
        poll(counter, 20),
    )
    .map_err(|_| ())
}

/// The vendor's `phy_dc_iq_est` at control 0x800: the enable, the ready
/// bit polled (10 000 samples, a microsecond between, the count ours), the
/// three accumulators when ready, the disable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_dc_iq_est`).
fn estimate<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) -> Run {
    use oer_chips_esp32s31_hal::radio::phy::iq_estimator;
    vendor_enable(counter, hardware, 0x800);
    let mut ready = false;
    for _ in 0..10_000 {
        if iq_estimator::sample_readiness(hardware) == iq_estimator::EstimatorReadiness::Ready {
            ready = true;
            break;
        }
        settle(counter, 1);
    }
    if ready {
        let _run = iq_estimator::read_dc_iq_accumulators(hardware);
    }
    vendor_disable(counter, hardware);
    if ready { Ok(()) } else { Err(()) }
}

/// `phy_rxdc_est_min`: `estimates` DC/IQ estimates.
///
/// SOURCE: ROM_REV0_PHY_RX_DCO (`phy_rxdc_est_min` over `phy_dc_iq_est`).
fn minimum<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    estimates: u32,
) -> Run {
    for _ in 0..estimates {
        estimate(counter, hardware)?;
    }
    Ok(())
}

/// `phy_pbus_rx_dco_cal_1step_new`, one search from the unset codes at
/// `path`: the control cleared, the BB group's second result read, then
/// `rounds` rounds of both codes, each level forced (none at the radio
/// stage) with its 10 µs and its minimum; the codes forced last, whatever
/// the rounds did; the control left.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE
/// (`phy_pbus_rx_dco_cal_1step_new`).
fn search<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    path: PbusPath,
    levels: &[Option<u16>],
    rounds: u32,
    estimates: u32,
) -> Run {
    use oer_chips_esp32s31_hal::radio::phy::{pbus::read_result, rx_dco};
    rx_dco::clear_control(hardware);
    let _run = read_result(hardware, PbusPoint::new(Bb, Second));
    let mut body = || {
        for _ in 0..rounds {
            forced(
                counter,
                hardware,
                &[(DcoA, path, 0x100), (DcoB, path, 0x100)],
            )?;
            for level in levels {
                if let Some(level) = level {
                    forced(counter, hardware, &[(Bb, Second, *level)])?;
                }
                settle(counter, 10);
                minimum(counter, hardware, estimates)?;
            }
        }
        Ok(())
    };
    let run = body();
    let codes = forced_each(
        counter,
        hardware,
        &[(DcoA, path, 0x100), (DcoB, path, 0x100)],
    );
    rx_dco::leave_control(hardware);
    run.and(codes)
}

/// A gain's set-up: the codes unset at the first paths, the baseband's
/// second paths, the gain's three force tests.
fn gain<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    value: u16,
) -> Run {
    forced(
        counter,
        hardware,
        &[
            (DcoA, First, 0x100),
            (DcoB, First, 0x100),
            (DcoA, Second, 0x100),
            (DcoB, Second, 0x100),
            (Bb, Second, 0),
            (Rfrx, First, value),
            (Rfrx, Second, u16::from(PATH)),
        ],
    )
}

/// A bank's calibration set-up: the DC calibration's registers, the table
/// frequency 2 484 MHz (index 84, its ready bit polled 10 000 samples, a
/// microsecond between, the count ours), the debug mode, the paths on,
/// both clocks on; ending at its first fault.
fn bank_set_up<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
) -> Run {
    use oer_chips_esp32s31_hal::{
        radio::phy::{frequency, pbus},
        system::owner::SharedPhyAccess,
        types::{PhyClockPair::Enabled, PhyRxGainDcCalibration},
    };
    hardware.enable_phy_calibration_clock();
    hardware.set_rx_gain_dc_calibration(PhyRxGainDcCalibration::Enabled);
    frequency::start_channel_switch(hardware, 84);
    settle(counter, 1);
    frequency::clear_channel_switch(hardware);
    settle(counter, 10);
    let mut ready = false;
    for sample in 0..10_000 {
        if sample != 0 {
            settle(counter, 1);
        }
        if frequency::sample_frequency_ready(hardware) {
            ready = true;
            break;
        }
    }
    if !ready {
        return Err(());
    }
    frequency::configure_nrx_frequency(hardware, 2_484);
    oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
    forced(counter, hardware, &rx_on(PATH))?;
    pbus::configure_rx_clock(hardware, Enabled);
    pbus::configure_tx_clock(hardware, Enabled);
    Ok(())
}

/// A bank's calibration take-down, `phy_rxdc_cal_clear`'s: both clocks
/// off, the paths off (each), the work mode, the registers back.
fn bank_take_down<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
) -> Run {
    use oer_chips_esp32s31_hal::{
        radio::phy::pbus,
        system::owner::SharedPhyAccess,
        types::{PhyClockPair::Disabled, PhyRxGainDcCalibration},
    };
    pbus::configure_rx_clock(hardware, Disabled);
    pbus::configure_tx_clock(hardware, Disabled);
    let run = forced_each(counter, hardware, &RX_OFF);
    work_mode(counter, hardware);
    hardware.set_rx_gain_dc_calibration(PhyRxGainDcCalibration::Disabled);
    run
}

/// The shared bank's calibration: its first BB result forced with bit 1
/// set, its enable off around its eleven gains (each with its mixer and
/// its baseband search), on again whatever they did.
fn shared_bank<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    receiver: Receiver,
) -> Run {
    use oer_chips_esp32s31_hal::radio::phy::pbus::read_result;
    let (rounds, _) = receiver.rounds();
    let first = read_result(hardware, PbusPoint::new(Bb, First));
    forced(counter, hardware, &[(Bb, First, first | 2)])?;
    let mut gains = || {
        shared_field(counter, hardware, 0)?;
        for (value, mixer) in SHARED_GAINS.into_iter().zip(SHARED_MIXERS) {
            gain(counter, hardware, value)?;
            forced(counter, hardware, &[(Rfrx, Second, mixer)])?;
            search(
                counter,
                hardware,
                First,
                &LEVELS,
                rounds,
                receiver.estimates(),
            )?;
        }
        Ok(())
    };
    let run = gains();
    run.and(shared_field(counter, hardware, 1))
}

/// The Wi-Fi bank's calibration: its first gain, the five fine searches,
/// its seven other gains.
fn wifi_bank<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    receiver: Receiver,
) -> Run {
    let (baseband, radio) = receiver.rounds();
    for (index, value) in WIFI_GAINS.into_iter().enumerate() {
        gain(counter, hardware, value)?;
        search(
            counter,
            hardware,
            First,
            &LEVELS,
            baseband,
            receiver.estimates(),
        )?;
        if index == 0 {
            counter.label("the fine searches");
            for code in FINE {
                forced(counter, hardware, &[(Bb, Second, code)])?;
                search(
                    counter,
                    hardware,
                    Second,
                    &[None],
                    radio,
                    receiver.estimates(),
                )?;
            }
        }
    }
    Ok(())
}

/// Each round's levels of a baseband search: low, then high.
const LEVELS: [Option<u16>; 2] = [Some(0), Some(0x20)];

/// Both banks' calibrations, the shared bank first, each inside its set-up
/// and take-down, ending at the first fault.
fn calibrate<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    receiver: Receiver,
) -> Run {
    for shared in [true, false] {
        counter.label(if shared {
            "the shared bank"
        } else {
            "the Wi-Fi bank"
        });
        let run = bank_set_up(counter, hardware).and_then(|()| {
            if shared {
                shared_bank(counter, hardware, receiver)
            } else {
                wifi_bank(counter, hardware, receiver)
            }
        });
        let down = bank_take_down(counter, hardware);
        run.and(down)?;
    }
    Ok(())
}

/// One bank's gain memory published, `phy_wr_rx_gain_mem_new`: the debug
/// mode, the paths on, both clocks on, every entry (`dc` and `index_dc`
/// its DC pairs), both clocks off, the paths on again, the work mode.
fn publish<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    entries: impl Iterator<Item = (u8, u16, u32, u8)>,
    dc: [u16; 2],
    index_dc: [u16; 2],
) -> Run {
    use oer_chips_esp32s31_hal::{
        radio::phy::{memory, pbus},
        types::PhyClockPair::{Disabled, Enabled},
    };
    oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
    let body = || {
        forced(counter, hardware, &rx_on(PATH))?;
        pbus::configure_rx_clock(hardware, Enabled);
        pbus::configure_tx_clock(hardware, Enabled);
        for (index, auxiliary, encoded, mixer) in entries {
            memory::program_gain_memory_entry(
                hardware,
                memory::PhyGainMemoryEntry::generated_receive(
                    index, dc, index_dc, auxiliary, encoded, mixer, PATH,
                ),
            );
        }
        pbus::configure_rx_clock(hardware, Disabled);
        pbus::configure_tx_clock(hardware, Disabled);
        forced(counter, hardware, &rx_on(PATH))
    };
    let run = body();
    work_mode(counter, hardware);
    run
}

/// Which of the procedure's parts a run takes, as its parameters choose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Parts {
    /// The DC calibration and the publication.
    Whole,
    /// The publication of the tables lent.
    Publication,
    /// Neither: the tables initialized.
    Neither,
}

/// The vendor's `phy_set_rx_gain_table` over `receiver`: when `parts`
/// asks, the DC control cleared around both banks' calibrations; when it
/// asks, both banks' publication, the Wi-Fi bank's entries carrying
/// `tables`' fine pair and both banks' its index pair; then the gain
/// limits and the IQ correction. A fault ends it after the take-downs of
/// the levels open.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
fn vendor<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    receiver: Receiver,
    parts: Parts,
    tables: [[u16; 2]; 2],
) -> Run {
    use oer_chips_esp32s31_hal::radio::phy::{agc, baseband, rx_dco};
    if parts == Parts::Whole {
        rx_dco::clear_control(hardware);
        let run = calibrate(counter, hardware, receiver);
        rx_dco::leave_control(hardware);
        run?;
    }
    if parts != Parts::Neither {
        counter.label("the publication");
        let [fine, index_dc] = tables;
        let wifi = (0..)
            .zip(memory::WIFI)
            .map(|(index, encoded)| (index, 3, encoded, 7));
        publish(counter, hardware, wifi, fine, index_dc)?;
        let shared = (0x50..)
            .zip(memory::SHARED)
            .map(|(index, (encoded, mixer))| (index, 0, encoded, mixer));
        publish(counter, hardware, shared, [0x100; 2], index_dc)?;
    }
    agc::configure_rx_gain_limits(hardware, 0x47);
    baseband::enable_iq_correction(hardware);
    Ok(())
}

/// The procedure over `tables` with `parameters`: its result, the tables it
/// left and its record.
fn procedure<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    record: &mut PhyRecord,
    parameters: PhyRxGainInitParameters,
    mut tables: PhyRxGainTables,
) -> (Result<PhyRxGainInitOutcome, PhyFault>, PhyRxGainTables) {
    let result = crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
        counter,
        hardware,
        &parameters,
        &mut tables,
        record,
        |_, _| {},
    );
    (result, tables)
}

/// The whole graph in the vendor's order, over a receiver whose searches
/// converge at once and over one whose searches run their rounds out: its
/// outcome, every table at the codes the searches end at.
#[test]
fn the_whole_graph_is_the_vendor_s() {
    let cases = [Receiver::Quiet, Receiver::Loud]
        .into_iter()
        .flat_map(|receiver| [(receiver, UNSET), (receiver, LENT)]);
    for (receiver, lent) in cases {
        let ((result, left), record) = same(
            || models(receiver),
            |counter, hardware, record| procedure(counter, hardware, record, WHOLE, lent),
            |counter, hardware| {
                let _run = vendor(counter, hardware, receiver, Parts::Whole, [[0x100; 2]; 2]);
            },
        );
        let outcome = result.expect("the procedure ends");
        assert_eq!(record, PhyRecord::Clean, "{receiver:?}");
        assert_eq!(left, UNSET, "{receiver:?}");
        assert!(outcome.generated_tables);
        assert_eq!(outcome.wifi_last_index, 0x47);
        assert_eq!(outcome.shared_last_index, 0x4b);
        assert!(outcome.dc.is_some());
    }
}

/// Each path the parameters choose is the vendor's, with and without the
/// saturation found: the whole graph when neither the DC nor the tables
/// are done, the publication of the tables lent when the DC is, neither
/// when the tables are; the gain limits and the IQ correction always. The
/// tables lent are left as they were but by the calibration.
#[test]
fn each_path_the_parameters_choose_is_the_vendor_s() {
    let cases = [
        (false, false, Parts::Whole),
        (true, false, Parts::Publication),
        (false, true, Parts::Neither),
        (true, true, Parts::Neither),
    ];
    for (dc_calibrated, tables_initialized, parts) in cases {
        for rx_saturation_detected in [false, true] {
            let mut parameters = WHOLE;
            parameters.dc_calibrated = dc_calibrated;
            parameters.tables_initialized = tables_initialized;
            parameters.dc.rx_saturation_detected = rx_saturation_detected;
            let published = match parts {
                Parts::Whole => [[0x100; 2]; 2],
                Parts::Publication | Parts::Neither => [[0x122; 2], [0x111; 2]],
            };
            let ((result, left), record) = same(
                || models(Receiver::Quiet),
                |counter, hardware, record| procedure(counter, hardware, record, parameters, LENT),
                |counter, hardware| {
                    let _run = vendor(counter, hardware, Receiver::Quiet, parts, published);
                },
            );
            let outcome = result.expect("the procedure ends");
            assert_eq!(record, PhyRecord::Clean);
            assert_eq!(outcome.dc.is_some(), parts == Parts::Whole, "{parts:?}");
            assert_eq!(outcome.generated_tables, !tables_initialized);
            let expected = if parts == Parts::Whole { UNSET } else { LENT };
            assert_eq!(left, expected, "{parts:?}");
        }
    }
}

/// A fault anywhere ends the procedure with it, after the take-downs of
/// the levels open, in the vendor's order: PBUS stuck from each of the
/// whole graph's 332 force tests on (its take-downs' each attempted), the
/// estimator never ready again from each of its 43 estimates on, the
/// table frequency never ready or ready at the poll's last sample, either
/// analog host stuck from each of the shared field's four commands on, or
/// busy after a write's command; and no fault, whatever the BB group's
/// first result.
#[test]
fn a_fault_ends_the_procedure_after_the_take_downs_open() {
    use FrequencyReadiness::{After, Never};
    let pbus = (0..=332).map(|stuck| (Fault::Pbus(stuck), (stuck < 332).then_some(PhyFault::Pbus)));
    let estimator = (0..=43).map(|ready| {
        (
            Fault::Estimator(ready),
            (ready < 43).then_some(PhyFault::EstimatorReady),
        )
    });
    let frequency = [
        (Fault::Frequency(Never), Some(PhyFault::FrequencyReady)),
        (Fault::Frequency(After(9_999)), None),
        (
            Fault::Frequency(After(10_000)),
            Some(PhyFault::FrequencyReady),
        ),
    ];
    let analog = (0..=4).map(|stuck| {
        (
            Fault::Analog(stuck),
            (stuck < 4).then_some(PhyFault::AnalogBus),
        )
    });
    // A field write is two commands, its read and its write: the off's
    // write, the on's, or both run out; the on is written after the off's
    // fault.
    let busy = [&[1][..], &[3], &[1, 3]]
        .map(|commands| (Fault::AnalogBusy(commands), Some(PhyFault::AnalogBus)));
    // The shared bank forces its first result with bit 1 set: either way.
    let results = [[0x105, 0], [0x107, 0x7f]].map(|results| (Fault::Results(results), None));
    let cases = pbus
        .chain(estimator)
        .chain(frequency)
        .chain(analog)
        .chain(busy)
        .chain(results);
    for (fault, expected) in cases {
        let ((result, left), record) = same(
            || faulty(Receiver::Quiet, fault),
            |counter, hardware, record| procedure(counter, hardware, record, WHOLE, LENT),
            |counter, hardware| {
                let _run = vendor(
                    counter,
                    hardware,
                    Receiver::Quiet,
                    Parts::Whole,
                    [[0x100; 2]; 2],
                );
            },
        );
        match expected {
            Some(fault_found) => {
                assert_eq!(result.map(|_| ()), Err(fault_found), "{fault:?}");
                // The fault's site, which every record after it shares.
                let site = match fault_found {
                    PhyFault::FrequencyReady => WaitSite::RxGainFrequency,
                    PhyFault::AnalogBus => WaitSite::RxGainField,
                    _ => WaitSite::RxGain,
                };
                assert!(
                    matches!(record.last(), Some(ExhaustedWait { site: found, .. }) if found == site),
                    "{fault:?}: {record:?}"
                );
                // A wait a fault: each busy completion, or the one estimate
                // or frequency; a stuck device fails every wait after it,
                // the take-downs' among them.
                match fault {
                    Fault::Pbus(_) | Fault::Analog(_) => assert!(record.count() >= 1),
                    Fault::AnalogBusy(busy) => {
                        assert_eq!(usize::from(record.count()), busy.len(), "{fault:?}");
                    }
                    _ => assert_eq!(record.count(), 1, "{fault:?}"),
                }
            }
            None => {
                assert!(result.is_ok(), "{fault:?}: {result:?}");
                assert_eq!(record, PhyRecord::Clean, "{fault:?}");
                assert_eq!(left, UNSET, "{fault:?}");
            }
        }
    }
}

/// Each level of the procedure is taken down once on either arm, by its
/// scope on the body's end and on its failure, as the vendor's order
/// does: the bank's set-up and its take-down; the shared field off and on
/// again; the codes forced at the search's end, the found ones once the
/// body has set them, the initial ones on a body that fails before.
#[test]
fn each_level_takes_itself_down_once_on_either_arm() {
    use crate::rx::gain::{CalibrationBank, ForcedCodes, SharedCalibrationOff};
    use crate::scope::within;
    for fails in [false, true] {
        let (result, record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| {
                let bank =
                    CalibrationBank::<RomShortDelay, _, _>::new(counter, hardware, record, PATH);
                within(bank, |_| body(fails))
            },
            |counter, hardware| {
                let _run = bank_set_up(counter, hardware);
                let _run = bank_take_down(counter, hardware);
            },
        );
        assert_eq!(
            (result, record),
            (body(fails), PhyRecord::Clean),
            "fails: {fails}"
        );

        let (result, record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| {
                within(SharedCalibrationOff::new(counter, hardware, record), |_| {
                    body(fails)
                })
            },
            |counter, hardware| {
                let _run = shared_field(counter, hardware, 0);
                let _run = shared_field(counter, hardware, 1);
            },
        );
        assert_eq!(
            (result, record),
            (body(fails), PhyRecord::Clean),
            "fails: {fails}"
        );

        let (initial, found) = ([0x101, 0x102], [0x0a1, 0x0a2]);
        let ended = if fails { initial } else { found };
        let (result, record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| {
                let codes = ForcedCodes::new(counter, hardware, record, Second, initial);
                within(codes, |codes| {
                    body(fails)?;
                    codes.leave(found);
                    Ok(())
                })
            },
            |counter, hardware| {
                let _run = forced_each(
                    counter,
                    hardware,
                    &[(DcoA, Second, ended[0]), (DcoB, Second, ended[1])],
                );
            },
        );
        assert_eq!(
            (result, record),
            (body(fails), PhyRecord::Clean),
            "fails: {fails}"
        );
    }
}

/// The whole graph over `devices`, alone: its result, the tables it left,
/// its record and the force tests PBUS saw published.
fn alone(
    devices: Devices,
) -> (
    Result<PhyRxGainInitOutcome, PhyFault>,
    PhyRxGainTables,
    PhyRecord,
    std::vec::Vec<Published>,
) {
    let mut log = JournalLog::marked(devices);
    let ((result, left), record) = marked(&mut log, |counter, hardware, record| {
        procedure(counter, hardware, record, WHOLE, UNSET)
    });
    (result, left, record, log.answers().pbus.published())
}

/// The models with the estimator's accumulators as `accumulators` say,
/// and PBUS's BB group's results as `results` (none: as written).
fn measuring(accumulators: Accumulators, results: Option<[u16; 2]>) -> Devices {
    let mut devices = models(Receiver::Quiet);
    devices.pbus = Pbus::with_bb_results(PbusScript::Idle(HostIdle::AtFirstRead), results);
    devices.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(0),
        activity: Activity::First(0),
        accumulators,
        signal: Signal::Constant([0; 4]),
    });
    devices
}

/// The accumulators of an offset the baseband reads as an I of `i` (its
/// estimate's shift 4 under the searches' control `0x800`), with no Q and
/// a power every minimum admits at once.
const fn baseband_i(i: i32) -> [i32; 3] {
    [i * 16 * 0x801, 0, 0x40]
}

/// The accumulators the radio stage reads as an I of `i` (its shift 6).
const fn radio_i(i: i32) -> [i32; 3] {
    [i * 64 * 0x801, 0, 0x40]
}

/// The quality of the whole graph over `devices`, which ends clean.
fn quality(
    devices: Devices,
) -> (
    crate::rx::gain_calibration::PhyRxGainDcQuality,
    PhyRxGainTables,
) {
    let (result, left, record, _) = alone(devices);
    assert_eq!(record, PhyRecord::Clean);
    let quality = result.expect("the procedure ends").dc;
    (quality.expect("the DC searches ran"), left)
}

/// Each bank's baseband search has its own threshold: an offset of 10
/// between the level's two estimates lies within the shared bank's 25,
/// whose searches converge, and outside the Wi-Fi bank's 3, whose
/// searches do not. The first fine code forces level 0 and converges;
/// the others' radio estimate of 2 lies outside the radio stage's 1.
#[test]
fn each_bank_s_search_has_its_own_threshold() {
    let (quality, _) = quality(measuring(
        Accumulators::ByLevel {
            level_0: [0, 0, 0x40],
            raised: baseband_i(10),
        },
        None,
    ));
    assert_eq!(quality.shared_baseband(), [true; 11]);
    assert_eq!(quality.wifi_baseband(), [false; 8]);
    assert_eq!(quality.wifi_fine(), [true, false, false, false, false]);
}

/// The radio stage's threshold is twice the population of the BB group's
/// second result's low six bits, plus one: a population of 2 makes 5,
/// outside which a radio estimate of 8 lies.
#[test]
fn the_radio_threshold_counts_the_pbus_result_s_population() {
    for (second, converged) in [(0b11, false), (0b111_1111, true)] {
        let (quality, _) = quality(measuring(
            Accumulators::ByLevel {
                level_0: [0, 0, 0x40],
                raised: radio_i(8),
            },
            Some([0, second]),
        ));
        assert_eq!(
            quality.wifi_fine(),
            [true, converged, converged, converged, converged],
            "{second:#b}"
        );
    }
}

/// A radio minimum that admits no estimate (the estimator was active in
/// its poll) answers the search's last measurement, its power the
/// vendor's 0x38: the first fine code's search moves its I by that
/// measurement at every round after its first, whose estimate of 4 alone
/// was admitted.
#[test]
fn a_radio_minimum_without_an_estimate_answers_the_last_measurement() {
    // Before the first fine code: the shared bank's 11 searches and the
    // Wi-Fi bank's first, each converged at its first round of two
    // estimates.
    let first_radio = 2 * (11 + 1);
    let mut devices = measuring(Accumulators::Constant(radio_i(4)), None);
    devices.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(1),
        activity: Activity::FromEstimate(first_radio + 1),
        accumulators: Accumulators::Constant(radio_i(4)),
        signal: Signal::Constant([0; 4]),
    });
    let (quality, left) = quality(devices);
    assert_eq!(quality.shared_baseband(), [true; 11]);
    assert!(quality.wifi_baseband()[0]);
    // Its eight rounds move the I by 4 at each but the last.
    assert_eq!(left.wifi_fine_dc[0], [0x100 - 7 * 4, 0x100]);
}

/// The codes at which a receiver's offset is cancelled: at the DCO's
/// first path, which the baseband searches move, and at its second, which
/// the fine searches move. Both of the first path's lie above the codes
/// unset, where the shared bank's coarser correction reaches its
/// threshold.
const CANCEL_FIRST: [u16; 2] = [0x109, 0x10c];
const CANCEL_SECOND: [u16; 2] = [0x0e8, 0x112];

/// A receiver whose offset is the distance of the codes forced from
/// [`CANCEL_FIRST`] and [`CANCEL_SECOND`]: one code is one unit of a
/// radio estimate at the searches' control (four of a baseband one), and
/// no power.
fn plant() -> Devices {
    measuring(
        Accumulators::ByCodes {
            first: CANCEL_FIRST,
            second: CANCEL_SECOND,
            // The estimate's shift of a radio measurement and the
            // searches' control plus one.
            scale: (0x800 + 1) << 6,
            power: 0,
        },
        None,
    )
}

/// Over a receiver whose offset the codes cancel, every search moves its
/// codes and converges, and the tables hold what each found: the Wi-Fi
/// bank's gains the codes that cancel the first path's offset; the shared
/// bank's within its threshold of them, whose correction is coarser, and
/// every one of its gains the first's; the fine codes those that cancel
/// the second path's.
#[test]
fn the_tables_hold_the_codes_each_search_found() {
    let (result, left, record, _) = alone(plant());
    let outcome = result.expect("the procedure ends");
    assert!(outcome.dc.expect("the calibration ran").all_converged());
    assert_eq!(record, PhyRecord::Clean);
    assert_eq!(left.wifi_index_dc, [CANCEL_FIRST; 8]);
    assert_eq!(left.wifi_fine_dc, [CANCEL_SECOND; 5]);
    let shared = left.shared_index_dc[0];
    assert_eq!(left.shared_index_dc, [shared; 11]);
    assert_ne!(shared, [0x100; 2], "the shared bank's search moved");
    for (found, cancel) in shared.into_iter().zip(CANCEL_FIRST) {
        // The shared bank's baseband threshold, 25, over four units a code.
        let distance = i32::from(found) - i32::from(cancel);
        assert!(4 * distance.abs() <= 25, "{found:#x} against {cancel:#x}");
    }
}

/// The test of `value` at `selector` on `path`, as PBUS sees it.
fn test(selector: Selector, path: PbusPath, value: u16) -> Published {
    Published::at(PbusPoint::new(selector, path), value)
}

/// A later gain's search starts from the codes its bank's first gain
/// found, the first gain's from the codes unset: its first round forces
/// them at the DCO's first path right after the gain's set-up (and, in
/// the shared bank, its mixer). Over a receiver whose searches move the
/// codes.
#[test]
fn a_later_gain_s_search_starts_from_the_first_gain_s_codes() {
    let (result, left, _, published) = alone(plant());
    result.expect("the procedure ends");
    // The shared bank's gains come first and the Wi-Fi bank's last: a gain
    // both banks set is found from either end.
    let first_round = |value: u16, shared: bool| {
        // The gain's last three force tests: the RX-on's carry the same two
        // after another.
        let set = [
            test(Bb, Second, 0),
            test(Rfrx, First, value),
            test(Rfrx, Second, u16::from(PATH)),
        ];
        let mut found = published
            .windows(3)
            .enumerate()
            .filter(|(_, window)| *window == set)
            .map(|(at, _)| at);
        let found = if shared {
            found.next()
        } else {
            found.next_back()
        };
        let at = found.expect("the gain is set up") + 3 + usize::from(shared);
        let codes = &published[at..at + 2];
        let point = |test: &Published| (test.selector, test.path);
        assert_eq!(
            [point(&codes[0]), point(&codes[1])],
            [point(&test(DcoA, First, 0)), point(&test(DcoB, First, 0))],
            "{value:#x} at {at}"
        );
        [codes[0].value, codes[1].value]
    };
    for (index, value) in SHARED_GAINS.into_iter().enumerate() {
        let expected = if index == 0 {
            [0x100; 2]
        } else {
            left.shared_index_dc[0]
        };
        assert_eq!(first_round(value, true), expected, "shared {index}");
    }
    for (index, value) in WIFI_GAINS.into_iter().enumerate() {
        let expected = if index == 0 {
            [0x100; 2]
        } else {
            left.wifi_index_dc[0]
        };
        assert_eq!(first_round(value, false), expected, "Wi-Fi {index}");
    }
}

/// Each fine search after the first starts from the codes the last one
/// found, the first from the codes unset: its first round forces them at
/// the DCO's second path right after its fine code. Over a receiver whose
/// searches move the codes.
#[test]
fn each_fine_search_starts_from_the_last_one_s_codes() {
    let (result, left, _, published) = alone(plant());
    result.expect("the procedure ends");
    let point = |test: &Published| (test.selector, test.path);
    // A fine search begins with its code at the BB group's second path,
    // then its first round's codes at the DCO's second path; a baseband
    // round forces its level there and then estimates.
    let first_rounds: std::vec::Vec<[u16; 2]> = published
        .windows(3)
        .filter(|window| {
            point(&window[0]) == point(&test(Bb, Second, 0))
                && point(&window[1]) == point(&test(DcoA, Second, 0))
        })
        .map(|window| [window[1].value, window[2].value])
        .collect();
    let mut expected = std::vec![[0x100; 2]];
    expected.extend(left.wifi_fine_dc[..4].iter().copied());
    assert_eq!(first_rounds, expected);
}

/// The procedure over `devices` with `parameters`, its observer told each
/// event `told` keeps: its result, what was kept and the estimates the
/// estimator made.
fn observed<T>(
    devices: Devices,
    parameters: PhyRxGainInitParameters,
    mut told: impl FnMut(
        crate::tracking::observation::Operation,
        crate::tracking::observation::Event,
    ) -> Option<T>,
) -> (Result<(), PhyFault>, std::vec::Vec<T>, u32) {
    let mut log = JournalLog::marked(devices);
    let mut kept = std::vec::Vec::new();
    let (result, _) = marked(&mut log, |counter, hardware, record| {
        let mut tables = UNSET;
        crate::rx::gain::rx_gain::<RomShortDelay, _, _, _>(
            counter,
            hardware,
            &parameters,
            &mut tables,
            record,
            |operation, event| kept.extend(told(operation, event)),
        )
        .map(|_| ())
    });
    (result, kept, log.answers().estimator.estimates())
}

/// The observer is told each phase's edges: its start, and its completion
/// when the next one starts or the procedure ends; a fault fails the
/// phase it is in.
#[test]
fn the_observer_is_told_each_phase_s_edges() {
    use crate::tracking::observation::{Event, Operation};
    use Operation::{
        RxGainControlPhase as Control, RxGainDcPhase as Dc, RxGainPublishPhase as Publish,
    };
    // The phases' edges; under `radio-health` the searches' estimates come
    // between them.
    let edge = |operation, event| {
        matches!(event, Event::Started | Event::Completed | Event::Failed)
            .then_some((operation, event))
    };
    let edges = |phases: &[Operation]| {
        let mut events = std::vec::Vec::new();
        for (index, phase) in phases.iter().enumerate() {
            if let Some(before) = index.checked_sub(1).and_then(|before| phases.get(before)) {
                events.push((*before, Event::Completed));
            }
            events.push((*phase, Event::Started));
        }
        events
    };
    let published = PhyRxGainInitParameters {
        dc_calibrated: true,
        ..WHOLE
    };
    let initialized = PhyRxGainInitParameters {
        tables_initialized: true,
        ..WHOLE
    };
    for (p, phases) in [
        (WHOLE, &[Control, Dc, Control, Publish, Control][..]),
        (published, &[Publish, Control][..]),
        (initialized, &[Control][..]),
    ] {
        let (result, events, _) = observed(models(Receiver::Quiet), p, edge);
        assert_eq!(result, Ok(()));
        let mut expected = edges(phases);
        expected.push((Control, Event::Completed));
        assert_eq!(events, expected);
    }
    let (result, events, _) = observed(faulty(Receiver::Quiet, Fault::Pbus(0)), WHOLE, edge);
    assert_eq!(result, Err(PhyFault::Pbus));
    let mut expected = edges(&[Control, Dc]);
    expected.push((Dc, Event::Failed));
    assert_eq!(events, expected);
}

/// With `radio-health`, the observer is told each DC/IQ estimate of the
/// searches in its search's context, and each search's correction. The
/// first estimate is the shared bank's first gain's, at its low level;
/// the last radio stage's, the last fine code's.
#[cfg(feature = "radio-health")]
#[test]
fn the_observer_is_told_each_estimate_and_each_correction() {
    use crate::calibration::estimator::{PhyDcIqAccumulatorSnapshot, calculate_dc_iq_estimate};
    use crate::tracking::observation::{Event, health};
    /// An offset every search's first round accepts.
    const NEAR: [i32; 3] = [0x10, -0x08, 0x40];
    let mut devices = models(Receiver::Quiet);
    devices.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(0),
        activity: Activity::First(0),
        accumulators: Accumulators::Constant(NEAR),
        signal: Signal::Constant([0; 4]),
    });
    let (result, told, made) = observed(devices, WHOLE, |_, event| match event {
        Event::DcIq(estimate) => Some((Some(estimate), None)),
        Event::RxDcCorrection(correction) => Some((None, Some(correction))),
        _ => None,
    });
    assert_eq!(result, Ok(()));
    let estimates: std::vec::Vec<_> = told.iter().filter_map(|(estimate, _)| *estimate).collect();
    let corrections: std::vec::Vec<_> = told
        .iter()
        .filter_map(|(_, correction)| *correction)
        .collect();
    assert_eq!(u32::try_from(estimates.len()), Ok(made));
    // A correction a search: the shared bank's 11, the Wi-Fi bank's 8 and
    // its 5 fine codes.
    assert_eq!(corrections.len(), 11 + 8 + 5);
    let [i, q, power] = NEAR;
    let measured = |mode: u8| {
        let estimate = calculate_dc_iq_estimate(
            PhyDcIqEstimateRequest {
                iteration: 0,
                chain: 1,
                control: 0x800,
                mode,
            },
            PhyDcIqAccumulatorSnapshot { i, q, power },
        );
        [estimate.i, estimate.q, estimate.power]
    };
    let frequency_code = estimates[0].request.context.frequency_code;
    assert!(frequency_code.is_some());
    let first = health::DcIq {
        request: health::Request {
            context: health::Context {
                gain: 0,
                measurement: 0,
                shared_radio: true,
                radio_stage: false,
                fine_code: None,
                high_level: false,
                frequency_code,
            },
            iteration: 0,
            chain: 1,
            control: 0x800,
            mode: 1,
        },
        estimate: measured(1),
        readiness_activity_edges: 0,
    };
    assert_eq!(estimates[0], first);
    let last = estimates
        .iter()
        .rev()
        .find(|estimate| estimate.request.context.radio_stage)
        .expect("the last fine code's estimate");
    assert_eq!(
        last.request.context,
        health::Context {
            gain: 0,
            measurement: 0,
            shared_radio: false,
            radio_stage: true,
            fine_code: Some(4),
            high_level: false,
            frequency_code,
        }
    );
    assert_eq!((last.request.mode, last.estimate), (0, measured(0)));
    // The first search ends at its first round's high level.
    assert_eq!(
        corrections[0].context,
        health::Context {
            measurement: 1,
            high_level: true,
            ..first.request.context
        }
    );
}

/// Each estimate is told with its search's measurement: two a round in a
/// baseband search, the low level's then the high one's; one a round in a
/// radio search, counted as the low one's. Each correction is told with
/// its search's last. Over a receiver whose searches move the codes, so
/// that searches run more than one round.
#[cfg(feature = "radio-health")]
#[test]
fn each_estimate_is_told_with_its_search_s_measurement() {
    use crate::tracking::observation::{Event, health};
    let (result, told, _) = observed(plant(), WHOLE, |_, event| match event {
        Event::DcIq(estimate) => Some((false, estimate.request.context)),
        Event::RxDcCorrection(correction) => Some((true, correction.context)),
        _ => None,
    });
    assert_eq!(result, Ok(()));
    let searches: std::vec::Vec<&[(bool, health::Context)]> = told
        .split_inclusive(|(correction, _)| *correction)
        .collect();
    assert_eq!(searches.len(), 11 + 8 + 5);
    let mut longest = 0;
    for search in searches {
        let (correction, estimates) = search.split_last().expect("a correction ends it");
        let radio = correction.1.radio_stage;
        let mut expected = 0_u8;
        let mut last = None;
        for (_, context) in estimates {
            if last.is_some_and(|last| last != context.measurement) {
                expected += if radio { 2 } else { 1 };
            }
            assert_eq!(context.measurement, expected, "{context:?}");
            assert_eq!(context.high_level, !radio && expected % 2 == 1);
            last = Some(context.measurement);
        }
        assert_eq!(Some(correction.1.measurement), last);
        longest = longest.max(expected);
    }
    assert!(longest >= 2, "a search ran more than one round");
}

/// A fault at any estimate leaves the state's tables as they were: the
/// procedure builds them beside the state's, and the bridge publishes
/// them after `Ok` alone. The run without a fault publishes.
#[test]
fn a_fault_at_each_estimate_leaves_the_state_s_tables() {
    use crate::tracking::calibration::{
        PhyCalibrationRxGainTransition, PhyCalibrationTrackingAction,
    };
    let run = |fault| {
        let mut state = crate::state::PhyState::default();
        state.publish_rx_gain_tables(&LENT);
        let mut log = JournalLog::marked(faulty(Receiver::Quiet, fault));
        let ((), _) = marked(&mut log, |counter, hardware, _| {
            PhyCalibrationRxGainTransition::lower(
                PhyCalibrationTrackingAction::RecalibrateRxGain,
                WHOLE,
            )
            .expect("the RX gain's action")
            .run::<RomShortDelay, _, _, _>(counter, hardware, &mut state, |_, _| {});
        });
        let estimates = log.answers().estimator.estimates();
        (state.rx_gain_tables(), state.record().count(), estimates)
    };
    let (published, faults, estimates) = run(Fault::None);
    assert_eq!((published, faults), (UNSET, 0));
    assert_eq!(estimates, 43);
    for estimate in 0..estimates {
        let (kept, faults, _) = run(Fault::Estimator(estimate));
        assert_eq!(faults, 1, "the estimate {estimate} ran out");
        assert_eq!(kept, LENT, "after a fault at the estimate {estimate}");
    }
}

/// The RX gain's bound counts its longest run: no search accepts a round,
/// every DC search takes its eight attempts, every force test is idle at
/// its last read. The run makes the bound's counts and spins within it
/// with its estimates ready at once.
#[test]
fn the_rx_gain_spins_within_its_bound() {
    use crate::{
        analog::pbus::FORCE_TEST_BOUND,
        calibration::estimator::DC_IQ_BOUND,
        rx::{
            dc_offset::{RX_DC_MINIMUM_BOUND, RX_DC_MINIMUM_MAX_ATTEMPTS},
            gain::{BASEBAND_ROUNDS, RADIO_ROUNDS, RX_GAIN_BOUND, SEARCH_SETTLE_MICROS},
        },
    };
    let mut devices = models(Receiver::Loud);
    devices.pbus = Pbus::new(PbusScript::Idle(HostIdle::AfterEachCommand(
        oer_portable_time::Duration::from_micros(
            crate::executor::wait::poll::OBSERVATION_MICROS + 1,
        ),
    )));
    let mut log = JournalLog::marked(devices);
    let ((result, _), _) = marked(&mut log, |counter, hardware, record| {
        procedure(counter, hardware, record, WHOLE, UNSET)
    });
    assert!(result.is_ok(), "{result:?}");
    let micros = u64::from(log.time().now());
    // The searches: a baseband one for each of the 8 Wi-Fi gains and the
    // 11 shared ones, a radio one for each fine code.
    let baseband = 19 * u64::from(BASEBAND_ROUNDS);
    let radio = 5 * u64::from(RADIO_ROUNDS);
    let minimums = 2 * baseband + radio;
    let estimates = u64::from(log.answers().estimator.estimates());
    assert_eq!(estimates, minimums * u64::from(RX_DC_MINIMUM_MAX_ATTEMPTS));
    // Each bank's seven RX-on and three RX-off, the shared force, each
    // gain's DCO and gain forces (and the shared mixer), each search's
    // rounds and its cleanup, each fine code's force, and each bank's
    // publication's twice seven RX-on.
    let forces = u64::try_from(log.answers().pbus.commands()).expect("a small count");
    assert_eq!(
        forces,
        2 * (7 + 3)
            + 1
            + 8 * 7
            + 11 * 8
            + 19 * 2
            + 4 * baseband
            + 5 * (1 + 2)
            + 2 * radio
            + 2 * 2 * 7
    );
    let settles = 2 * baseband + radio;
    let field =
        crate::analog::i2c::FIELD_WRITE_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS;
    assert_eq!(
        RX_GAIN_BOUND.as_micros(),
        forces * FORCE_TEST_BOUND.as_micros()
            + minimums * RX_DC_MINIMUM_BOUND.as_micros()
            + settles * SEARCH_SETTLE_MICROS
            + 2 * field
            + 2 * crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
            // Each bank's and each publication's work mode: its two
            // settles.
            + 4 * 3
    );
    assert_eq!(
        RX_DC_MINIMUM_BOUND.as_micros(),
        u64::from(RX_DC_MINIMUM_MAX_ATTEMPTS) * DC_IQ_BOUND.as_micros()
    );
    assert!(micros <= RX_GAIN_BOUND.as_micros(), "{micros} µs");
}
