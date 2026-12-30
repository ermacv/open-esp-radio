//! The RX gain's calibration and publication, whole, on two runs over the
//! devices' models: the procedure and the vendor's `phy_set_rx_gain_table`
//! written out as HAL operations with literal values and settles.

use super::*;
use crate::calibration::baseband::PhyRxGainMemoryParameters;
use crate::calibration::estimator::WholeDb;
use crate::journal_runs::work_mode;
use crate::record::Cause;
use crate::rx::{
    gain::PhyRxGainInitParameters,
    gain_calibration::{PhyRxGainDcParameters, PhyRxGainTables},
};
use crate::tracking::{decision::Busy, parameters::CommonProgress};
use PbusPath::{First, Second};
use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
use oer_ip_espressif_fe_block::iq_correction::IqCorrection;
use oer_ip_espressif_fe_block::pbus::PathValue;
use oer_ip_espressif_fe_block::pbus_memory::{DcCode, EncodedReceiveGain, MixerDigitalGain};
use oer_ip_espressif_fe_model::pbus::Published;
use oer_ip_espressif_fe_model::readiness::Readiness;
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::pbus_of;

mod memory;

/// The receive path value of the runs, as the DC parameters and the gain
/// memory's both give it.
const PATH: u8 = 0xbf;

/// The parameters of the whole graph: the DC search and the publication.
const WHOLE: PhyRxGainInitParameters = PhyRxGainInitParameters {
    dc: PhyRxGainDcParameters {
        rx_saturation: crate::rx::saturation::RxSaturation::Clear,
    },
    memory: PhyRxGainMemoryParameters {
        wifi_auxiliary: oer_ip_espressif_fe_block::iq_correction::IqCorrection::new(0, 3),
    },
};

/// The tables of a calibration whose every search ends at its initial
/// codes: every pair the DCO's unset code.
const UNSET: PhyRxGainTables = PhyRxGainTables {
    wifi_index_dc: [crate::ReceiveDcPair::of([0x100; 2]); 8],
    wifi_fine_dc: [crate::ReceiveDcPair::of([0x100; 2]); 5],
    shared_index_dc: [crate::ReceiveDcPair::of([0x100; 2]); 11],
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
    wifi_index_dc: [crate::ReceiveDcPair::of([0x111; 2]); 8],
    wifi_fine_dc: [crate::ReceiveDcPair::of([0x122; 2]); 5],
    shared_index_dc: [crate::ReceiveDcPair::of([0x111; 2]); 11],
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
    Frequency(Readiness),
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
    use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogAsWritten;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogMaster;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
    let mut devices = devices(EstimatorScript {
        ready: match fault {
            Fault::Estimator(ready) => Readiness::StuckFrom(ready),
            _ => Readiness::AtFirstRead,
        },
        beside: 0,
        activity: Activity::First(0),
        accumulators: Accumulators::Constant(receiver.accumulators()),
        signal: Signal::Constant([0; 4]),
    });
    devices.fe.frequency = FrequencySynthesizer::with_readiness(
        0,
        match fault {
            Fault::Frequency(ready) => ready,
            _ => Readiness::AtFirstRead,
        },
    );
    match fault {
        Fault::Pbus(stuck) => devices.fe.pbus = pbus_of(PbusScript::StuckFrom(stuck)),
        Fault::Analog(stuck) => {
            devices.analog = AnalogMaster::new(
                HostScript::StuckFrom(stuck),
                AnalogAsWritten::behind_the_sensor_s_power_on(),
            );
        }
        Fault::AnalogBusy(commands) => {
            devices.analog = AnalogMaster::new(
                HostScript::BusyAfter {
                    commands,
                    busy: oer_portable_time_values::Duration::from_micros(30),
                },
                AnalogAsWritten::behind_the_sensor_s_power_on(),
            );
        }
        Fault::Results(results) => {
            devices.fe.pbus =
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    forces: &[(Selector, PbusPath, u16)],
) -> Run {
    let mut run = Ok(());
    for &(selector, path, value) in forces {
        run = run.and(vendor_force(counter, hardware, selector, path, value));
    }
    run
}

/// The shared calibration's enable written `value`, its bus waits 20 µs
/// each, ours; one that runs out is counted.
fn shared_field<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    value: u8,
) -> Run {
    use crate::analog::i2c::analog_i2c::bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE as FIELD;
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
    analog_bus::write_field(
        analog_master(hardware),
        routed_field(FIELD)
            .expect("a host serves it")
            .place(value)
            .expect("within the field"),
        poll(counter, Duration::from_micros(20)),
    )
    .map_err(|_| counter.ran_out())
}

/// The vendor's `phy_dc_iq_est` at control 0x800: the enable, the ready
/// bit polled (10 000 samples, a microsecond between, the count ours), the
/// three accumulators when ready, the disable.
///
/// SOURCE: ROM_REV0_PHY_IQ_ESTIMATOR (`phy_dc_iq_est`).
fn estimate<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) -> Run {
    vendor_enable(counter, hardware, 0x800);
    let mut ready = false;
    for _ in 0..10_000 {
        if oer_soc_espressif_esp32s31_hal::radio::phy::estimator(hardware).sample_readiness()
            == oer_ip_espressif_fe_block::estimator::EstimatorReadiness::Ready
        {
            ready = true;
            break;
        }
        settle(counter, Duration::from_micros(1));
    }
    if ready {
        let _run = oer_soc_espressif_esp32s31_hal::radio::phy::estimator(hardware)
            .read_dc_iq_accumulators();
    }
    vendor_disable(counter, hardware);
    if ready {
        Ok(())
    } else {
        counter.ran_out();
        Err(())
    }
}

/// `phy_rxdc_est_min`: `estimates` DC/IQ estimates.
///
/// SOURCE: ROM_REV0_PHY_RX_DCO (`phy_rxdc_est_min` over `phy_dc_iq_est`).
fn minimum<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    path: PbusPath,
    levels: &[Option<u16>],
    rounds: u32,
    estimates: u32,
) -> Run {
    oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).clear_control();
    let _run = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .read_result(PbusPoint::new(Bb, Second));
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
                settle(counter, Duration::from_micros(10));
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
    oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).leave_control();
    run.and(codes)
}

/// A gain's set-up: the codes unset at the first paths, the baseband's
/// second paths, the gain's three force tests.
fn gain<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) -> Run {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair::Enabled;
    use oer_ip_espressif_fe_block::registers::rx_gain_dc_control::Bits5_6Opaque as PhyRxGainDcCalibration;
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(hardware)
        .enable_calibration_clock();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_rx_gain_dc_calibration(PhyRxGainDcCalibration::Enabled);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .start_channel_switch(oer_portable_values_bounded::Index::constant::<84>());
    settle(counter, Duration::from_micros(1));
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
        .clear_channel_switch();
    settle(counter, Duration::from_micros(10));
    let mut ready = false;
    for sample in 0..10_000 {
        if sample != 0 {
            settle(counter, Duration::from_micros(1));
        }
        if oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(hardware)
            .frequency_ready()
        {
            ready = true;
            break;
        }
    }
    if !ready {
        counter.ran_out();
        return Err(());
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_channel(hardware)
        .configure_receiver_frequency(oer_ip_espressif_wifi_bb_block::channel::ReceiverMhz::new(
            2_484,
        ));
    crate::analog::pbus::debug_mode(hardware);
    forced(counter, hardware, &rx_on(PATH))?;
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_rx_clock_pair(Enabled);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_tx_clock_pair(Enabled);
    Ok(())
}

/// A bank's calibration take-down, `phy_rxdc_cal_clear`'s: both clocks
/// off, the paths off (each), the work mode, the registers back.
fn bank_take_down<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) -> Run {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair::Disabled;
    use oer_ip_espressif_fe_block::registers::rx_gain_dc_control::Bits5_6Opaque as PhyRxGainDcCalibration;

    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_rx_clock_pair(Disabled);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_tx_clock_pair(Disabled);
    let run = forced_each(counter, hardware, &RX_OFF);
    work_mode(counter, hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_rx_gain_dc_calibration(PhyRxGainDcCalibration::Disabled);
    run
}

/// The shared bank's calibration: its first BB result forced with bit 1
/// set, its enable off around its eleven gains (each with its mixer and
/// its baseband search), on again whatever they did; `ahead` is made before the first.
fn shared_bank<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    receiver: Receiver,
    ahead: impl FnOnce(&runs::RunCounter<'_, A>, &mut Journalled<'_, '_, A>) -> Run,
) -> Run {
    let (rounds, _) = receiver.rounds();
    let first = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .read_result(PbusPoint::new(Bb, First));
    forced(counter, hardware, &[(Bb, First, first.get() | 2)])?;
    let gains = || {
        shared_field(counter, hardware, 0)?;
        ahead(counter, hardware)?;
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    receiver: Receiver,
    ahead: impl FnOnce(&runs::RunCounter<'_, A>, &mut Journalled<'_, '_, A>) -> Run,
) -> Run {
    let mut ahead = Some(ahead);
    for shared in [true, false] {
        counter.label(if shared {
            "the shared bank"
        } else {
            "the Wi-Fi bank"
        });
        let run = bank_set_up(counter, hardware).and_then(|()| {
            if let Some(ahead) = ahead.take() {
                shared_bank(counter, hardware, receiver, ahead)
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    entries: impl Iterator<Item = (u8, IqCorrection, u32, MixerDigitalGain)>,
    dc: [u16; 2],
    index_dc: [u16; 2],
) -> Run {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair::Disabled;
    use oer_ip_espressif_fe_block::pbus::PhyClockPair::Enabled;
    crate::analog::pbus::debug_mode(hardware);
    let body = || {
        forced(counter, hardware, &rx_on(PATH))?;
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_rx_clock_pair(Enabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_tx_clock_pair(Enabled);
        for (index, auxiliary, encoded, mixer) in entries {
            oer_soc_espressif_esp32s31_hal::radio::phy::pbus_memory(hardware).write_gain_entry(
                oer_ip_espressif_fe_block::pbus_memory::PhyGainMemoryEntry::generated_receive(
                    oer_ip_espressif_fe_block::pbus_memory::TableMemoryIndex::new(index),
                    crate::ReceiveDcPair::of(dc).codes(),
                    crate::ReceiveDcPair::of(index_dc).codes(),
                    auxiliary,
                    EncodedReceiveGain::new(encoded),
                    mixer,
                    PathValue::new(PATH),
                ),
            );
        }
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_rx_clock_pair(Disabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware).set_tx_clock_pair(Disabled);
        forced(counter, hardware, &rx_on(PATH))
    };
    let run = body();
    work_mode(counter, hardware);
    run
}

/// The vendor's `phy_set_rx_gain_table` over `receiver`, its completion
/// bits clear: the DC control cleared around both banks' calibrations;
/// both banks' publication, the Wi-Fi bank's entries carrying `tables`'
/// fine pair and both banks' its index pair; then the gain limits and the
/// IQ correction. A fault ends it after the take-downs of the levels open.
///
/// SOURCE: BLOB_LIBPHY_PHY_SET_RX_GAIN_TABLE.
fn vendor<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    receiver: Receiver,
    tables: [[u16; 2]; 2],
) -> Run {
    vendor_behind(counter, hardware, receiver, tables, |_, _| Ok(()))
}

/// The pairs that a calibration from the unset codes ends at.
const UNSET_CODES: [[u16; 2]; 2] = [[0x100; 2]; 2];

/// [`vendor`] with `ahead` before its first search.
fn vendor_behind<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    receiver: Receiver,
    tables: [[u16; 2]; 2],
    ahead: impl FnOnce(&runs::RunCounter<'_, A>, &mut Journalled<'_, '_, A>) -> Run,
) -> Run {
    oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).clear_control();
    let run = calibrate(counter, hardware, receiver, ahead);
    oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).leave_control();
    run?;
    counter.label("the publication");
    let [fine, index_dc] = tables;
    let wifi = (0..).zip(memory::WIFI).map(|(index, encoded)| {
        // The correction's word is 3.
        (
            index,
            IqCorrection::new(0, 3),
            encoded,
            MixerDigitalGain::constant::<7>(),
        )
    });
    publish(counter, hardware, wifi, fine, index_dc)?;
    let shared = (0x50..)
        .zip(memory::SHARED)
        .map(|(index, (encoded, mixer))| {
            let mixer = MixerDigitalGain::new(mixer).expect("three bits");
            (index, IqCorrection::NONE, encoded, mixer)
        });
    publish(counter, hardware, shared, [0x100; 2], index_dc)?;
    oer_soc_espressif_esp32s31_hal::radio::phy::baseband_agc(hardware)
        .configure_rx_gain_limits(oer_portable_values_bounded::Index::constant::<0x47>());
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .enable_iq_corrections();
    Ok(())
}

/// The procedure over `tables` with `parameters`: its result, the tables it
/// left and its record.
fn procedure<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    record: &mut PhyRecord,
    parameters: PhyRxGainInitParameters,
    mut tables: PhyRxGainTables,
) -> (Result<(), PhyFault>, PhyRxGainTables) {
    let result =
        crate::rx::gain::rx_gain::<_, _>(counter, hardware, parameters, &mut tables, record);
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
                let _run = vendor(counter, hardware, receiver, [[0x100; 2]; 2]);
            },
        );
        assert_eq!(result, Ok(()), "{receiver:?}");
        assert_eq!(
            (record.waits(), record.vertices()),
            (PhyRecord::CLEAN.waits(), PhyRecord::CLEAN.vertices()),
            "{receiver:?}"
        );
        // A quiet receiver's searches converge at once and the record
        // keeps nothing; a loud one's run their rounds out, every one,
        // and the record keeps the calibration.
        match receiver {
            Receiver::Quiet => {
                assert_eq!(record.rx_dc(), crate::record::RxDcSearches::Converged);
            }
            Receiver::Loud => match record.rx_dc() {
                crate::record::RxDcSearches::Limited { last, count } => {
                    assert_eq!(count.get(), 1);
                    assert_eq!(last.iteration_limited(), 24);
                }
                crate::record::RxDcSearches::Converged => {
                    panic!("a loud receiver's searches run out")
                }
            },
        }
        assert_eq!(left, UNSET, "{receiver:?}");
    }
}

/// The whole graph is the vendor's with and without the saturation
/// found; the tables lent are left at the codes the searches end at.
#[test]
fn the_whole_graph_is_the_vendor_s_with_either_saturation() {
    for rx_saturation in [
        crate::rx::saturation::RxSaturation::Clear,
        crate::rx::saturation::RxSaturation::Detected,
    ] {
        let mut parameters = WHOLE;
        parameters.dc.rx_saturation = rx_saturation;
        let ((result, left), record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| procedure(counter, hardware, record, parameters, LENT),
            |counter, hardware| {
                let _run = vendor(counter, hardware, Receiver::Quiet, [[0x100; 2]; 2]);
            },
        );
        assert!(result.is_ok(), "{rx_saturation:?}");
        assert_eq!(record, PhyRecord::CLEAN);
        assert_eq!(left, UNSET, "{rx_saturation:?}");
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
    use Readiness::{After, Never};
    let pbus = (0..=332).map(|stuck| (Fault::Pbus(stuck), (stuck < 332).then_some(Cause::Pbus)));
    let estimator = (0..=43).map(|ready| {
        (
            Fault::Estimator(ready),
            (ready < 43).then_some(Cause::EstimatorReady),
        )
    });
    let frequency = [
        (Fault::Frequency(Never), Some(Cause::FrequencyReady)),
        (
            Fault::Frequency(After(crate::journal_runs::LAST_READY_SAMPLE)),
            None,
        ),
        (
            Fault::Frequency(After(
                crate::journal_runs::LAST_READY_SAMPLE.saturating_add(Duration::from_micros(1)),
            )),
            Some(Cause::FrequencyReady),
        ),
    ];
    let analog = (0..=4).map(|stuck| {
        (
            Fault::Analog(stuck),
            (stuck < 4).then_some(Cause::AnalogBus),
        )
    });
    // A field write is two commands, its read and its write: the off's
    // write, the on's, or both run out; the on is written after the off's
    // fault.
    let busy = [&[1][..], &[3], &[1, 3]]
        .map(|commands| (Fault::AnalogBusy(commands), Some(Cause::AnalogBus)));
    // The shared bank forces its first result with bit 1 set: either way.
    let results = [[0x105, 0], [0x107, 0x7f]].map(|results| (Fault::Results(results), None));
    let cases = pbus
        .chain(estimator)
        .chain(frequency)
        .chain(analog)
        .chain(busy)
        .chain(results);
    for (fault, expected) in cases {
        let ran_out = core::cell::Cell::new(0);
        let ((result, left), record) = same(
            || faulty(Receiver::Quiet, fault),
            |counter, hardware, record| procedure(counter, hardware, record, WHOLE, LENT),
            |counter, hardware| {
                let _run = vendor(counter, hardware, Receiver::Quiet, [[0x100; 2]; 2]);
                ran_out.set(counter.waits_run_out());
            },
        );
        match expected {
            Some(cause) => {
                assert_eq!(result.map(|_| ()), Err(PhyFault), "{fault:?}");
                // The fault's site and cause, which every record after it
                // shares.
                let site = match cause {
                    Cause::FrequencyReady => WaitSite::RxGainFrequency,
                    Cause::AnalogBus => WaitSite::RxGainField,
                    _ => WaitSite::RxGain,
                };
                assert_eq!(
                    record.last_cause(),
                    Some((site, cause)),
                    "{fault:?}: {record:?}"
                );
                // A wait a fault: each busy completion, or the one estimate
                // or frequency; a stuck device fails every wait after it,
                // the take-downs' among them, each recorded once: as many
                // as the vendor's run counted.
                match fault {
                    Fault::Pbus(_) | Fault::Analog(_) => {
                        assert!(ran_out.get() >= 1, "{fault:?}");
                        assert_eq!(record.count(), ran_out.get(), "{fault:?}");
                    }
                    Fault::AnalogBusy(busy) => {
                        assert_eq!(usize::from(record.count()), busy.len(), "{fault:?}");
                    }
                    _ => assert_eq!(record.count(), 1, "{fault:?}"),
                }
            }
            None => {
                assert!(result.is_ok(), "{fault:?}: {result:?}");
                assert_eq!(record, PhyRecord::CLEAN, "{fault:?}");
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
    for fails in [
        crate::journal_runs::Ends::Well,
        crate::journal_runs::Ends::Fails,
    ] {
        let (result, record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| {
                let bank = CalibrationBank::<_, _>::new(counter, hardware, record);
                within(bank, |_| body(fails))
            },
            |counter, hardware| {
                let _run = bank_set_up(counter, hardware);
                let _run = bank_take_down(counter, hardware);
            },
        );
        assert_eq!(
            (result, record),
            (body(fails), PhyRecord::CLEAN),
            "fails: {fails:?}"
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
            (body(fails), PhyRecord::CLEAN),
            "fails: {fails:?}"
        );

        let (initial, found) = ([0x101, 0x102], [0x0a1, 0x0a2]);
        let ended = if fails == crate::journal_runs::Ends::Fails {
            initial
        } else {
            found
        };
        let (result, record) = same(
            || models(Receiver::Quiet),
            |counter, hardware, record| {
                let codes = ForcedCodes::new(
                    counter,
                    hardware,
                    record,
                    Second,
                    crate::ReceiveDcPair::of(initial),
                );
                within(codes, |codes| {
                    body(fails)?;
                    codes.leave(crate::ReceiveDcPair::of(found));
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
            (body(fails), PhyRecord::CLEAN),
            "fails: {fails:?}"
        );
    }
}

/// The whole graph over `devices`, alone: its result, the tables it left,
/// its record and the force tests PBUS saw published.
fn alone(
    devices: Devices,
) -> (
    Result<(), PhyFault>,
    PhyRxGainTables,
    PhyRecord,
    std::vec::Vec<Published>,
) {
    let mut log = JournalLog::new(devices);
    let ((result, left), record) = journalled(&mut log, |counter, hardware, record| {
        procedure(counter, hardware, record, WHOLE, UNSET)
    });
    (result, left, record, log.answers().fe.pbus.published())
}

/// The models with the estimator's accumulators as `accumulators` say,
/// and PBUS's BB group's results as `results` (none: as written).
fn measuring(accumulators: Accumulators, results: Option<[u16; 2]>) -> Devices {
    let mut devices = models(Receiver::Quiet);
    devices.fe.pbus = Pbus::with_bb_results(PbusScript::Idle(HostIdle::AtFirstRead), results);
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::AtFirstRead,
        beside: 0,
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

/// The quality the whole graph over `devices` kept in its record: it ends
/// with no wait run out and every vertex found, and a search that did not
/// converge.
fn quality(
    devices: Devices,
) -> (
    crate::rx::gain_calibration::PhyRxGainDcQuality,
    PhyRxGainTables,
) {
    let (result, left, record, _) = alone(devices);
    assert_eq!(result, Ok(()));
    assert_eq!(
        (record.waits(), record.vertices()),
        (PhyRecord::CLEAN.waits(), PhyRecord::CLEAN.vertices())
    );
    match record.rx_dc() {
        crate::record::RxDcSearches::Limited { last, count } => {
            assert_eq!(count.get(), 1);
            (last, left)
        }
        crate::record::RxDcSearches::Converged => panic!("a search reached its limit"),
    }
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
    devices.fe.estimator = Estimator::new(EstimatorScript {
        ready: Readiness::After(oer_ip_espressif_fe_model::estimator::LONGEST_ESTIMATE),
        beside: 0,
        activity: Activity::FromEstimate(first_radio + 1),
        accumulators: Accumulators::Constant(radio_i(4)),
        signal: Signal::Constant([0; 4]),
    });
    let (quality, left) = quality(devices);
    assert_eq!(quality.shared_baseband(), [true; 11]);
    assert!(quality.wifi_baseband()[0]);
    // Its eight rounds move the I by 4 at each but the last.
    assert_eq!(
        left.wifi_fine_dc[0].codes().map(DcCode::get),
        [0x100 - 7 * 4, 0x100]
    );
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
    assert_eq!(result, Ok(()));
    // Every search converged: the record keeps nothing.
    assert_eq!(record, PhyRecord::CLEAN);
    assert_eq!(
        left.wifi_index_dc,
        [crate::ReceiveDcPair::of(CANCEL_FIRST); 8]
    );
    assert_eq!(
        left.wifi_fine_dc,
        [crate::ReceiveDcPair::of(CANCEL_SECOND); 5]
    );
    let shared = left.shared_index_dc[0];
    assert_eq!(left.shared_index_dc, [shared; 11]);
    let shared = shared.codes().map(DcCode::get);
    assert_ne!(shared, [0x100; 2], "the shared bank's search moved");
    for (found, cancel) in shared.into_iter().zip(CANCEL_FIRST) {
        // The shared bank's baseband threshold, 25, over four units a code.
        let distance = i32::from(found) - i32::from(cancel);
        assert!(4 * distance.abs() <= 25, "{found:#x} against {cancel:#x}");
    }
}

/// The test of `value` at `selector` on `path`, as PBUS sees it.
fn test(selector: Selector, path: PbusPath, value: u16) -> Published {
    Published::at(selector, path, value)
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
            left.shared_index_dc[0].codes().map(DcCode::get)
        };
        assert_eq!(first_round(value, true), expected, "shared {index}");
    }
    for (index, value) in WIFI_GAINS.into_iter().enumerate() {
        let expected = if index == 0 {
            [0x100; 2]
        } else {
            left.wifi_index_dc[0].codes().map(DcCode::get)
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
    expected.extend(
        left.wifi_fine_dc[..4]
            .iter()
            .map(|pair| pair.codes().map(DcCode::get)),
    );
    assert_eq!(first_rounds, expected);
}

/// The RX gain's longest run: no search accepts a round, so a baseband search ends after its
/// twelfth and a radio one after its eighth, and every DC search takes its eight attempts; every
/// force test is idle at its last read.
#[test]
fn searches_that_accept_no_round_end_after_their_last() {
    let mut devices = models(Receiver::Loud);
    devices.fe.pbus = pbus_of(PbusScript::Idle(HostIdle::AfterEachCommand(
        oer_portable_time_values::Duration::from_micros(
            crate::wait::poll::OBSERVATION.limit().as_micros() + 1,
        ),
    )));
    let mut log = JournalLog::new(devices);
    let ((result, _), _) = journalled(&mut log, |counter, hardware, record| {
        procedure(counter, hardware, record, WHOLE, UNSET)
    });
    assert!(result.is_ok(), "{result:?}");
    // The searches: a baseband one for each of the 8 Wi-Fi gains and the
    // 11 shared ones, a radio one for each fine code.
    let baseband = 19 * 12;
    let radio = 5 * 8;
    let minimums = 2 * baseband + radio;
    let estimates = u64::from(log.answers().fe.estimator.estimates());
    assert_eq!(estimates, minimums * 8);
    // Each bank's seven RX-on and three RX-off, the shared force, each
    // gain's DCO and gain forces (and the shared mixer), each search's
    // rounds and its cleanup, each fine code's force, and each bank's
    // publication's twice seven RX-on.
    let forces = u64::try_from(log.answers().fe.pbus.commands()).expect("a small count");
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
}

/// The estimate by which the calibration listens, at the shared bank's eighth gain under the codes that `dc` holds
/// there: the gain's set-up and its mixer, the codes at the first paths, the settle, one estimate.
fn listening<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    dc: u16,
) -> Run {
    gain(counter, hardware, 0x7b)?;
    forced(
        counter,
        hardware,
        &[(Rfrx, Second, 0xb8), (DcoA, First, dc), (DcoB, First, dc)],
    )?;
    settle(counter, Duration::from_micros(10));
    estimate(counter, hardware)
}

/// The procedure told to keep the codes of a busy channel, over `lent`: what it answered and the tables it left.
fn keeping<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    record: &mut PhyRecord,
    mut lent: PhyRxGainTables,
) -> (Result<CommonProgress, PhyFault>, PhyRxGainTables) {
    let answer = crate::rx::gain::rx_gain_unless_busy::<_, _>(
        counter,
        hardware,
        WHOLE,
        &mut lent,
        record,
        Busy::Keep,
    );
    (answer, lent)
}

/// A channel with a source: the shared bank is set up, one estimate is made, and everything is taken down. No
/// table is written, no gain memory and no limit, and the record has no search.
#[test]
fn a_busy_channel_leaves_the_codes_and_takes_every_level_down() {
    let ((answer, left), record) = same(
        || models(Receiver::Loud),
        |counter, hardware, record| keeping(counter, hardware, record, LENT),
        |counter, hardware| {
            oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).clear_control();
            let _run = bank_set_up(counter, hardware);
            let first = oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
                .read_result(PbusPoint::new(Bb, First));
            let _run = forced(counter, hardware, &[(Bb, First, first.get() | 2)]);
            let _run = shared_field(counter, hardware, 0);
            let _run = listening(counter, hardware, 0x111);
            let _run = shared_field(counter, hardware, 1);
            let _run = bank_take_down(counter, hardware);
            oer_soc_espressif_esp32s31_hal::radio::phy::receive_dc_offset(hardware).leave_control();
        },
    );
    let Ok(CommonProgress::Kept { heard }) = answer else {
        panic!("{answer:?}")
    };
    assert!(heard > WholeDb::new(20), "{heard:?}");
    assert_eq!(left, LENT);
    assert_eq!(record.rx_dc(), crate::record::RxDcSearches::Converged);
}

/// A channel without one: the steps are the vendor's with the listening ahead of the first search, and the
/// tables are the calibration's.
#[test]
fn a_quiet_channel_is_listened_to_once_and_calibrated() {
    let ((answer, left), record) = same(
        || models(Receiver::Quiet),
        |counter, hardware, record| keeping(counter, hardware, record, LENT),
        |counter, hardware| {
            let _run = vendor_behind(counter, hardware, Receiver::Quiet, UNSET_CODES, |c, h| {
                listening(c, h, 0x111)
            });
        },
    );
    let Ok(CommonProgress::Committed { heard: Some(heard) }) = answer else {
        panic!("{answer:?}")
    };
    assert!(heard <= WholeDb::new(15), "{heard:?}");
    assert_eq!(left, UNSET);
    assert_eq!(record.rx_dc(), crate::record::RxDcSearches::Converged);
}

/// An estimate that never ends is a fault of the listening, and the levels are taken down behind it.
#[test]
fn a_listening_that_fails_is_a_fault() {
    let ((answer, left), record) = same(
        || faulty(Receiver::Quiet, Fault::Estimator(0)),
        |counter, hardware, record| keeping(counter, hardware, record, LENT),
        |counter, hardware| {
            let _run = vendor_behind(counter, hardware, Receiver::Quiet, UNSET_CODES, |c, h| {
                listening(c, h, 0x111)
            });
        },
    );
    assert_eq!(answer, Err(PhyFault));
    assert_eq!(left, LENT);
    assert!(record.last().is_some());
}
