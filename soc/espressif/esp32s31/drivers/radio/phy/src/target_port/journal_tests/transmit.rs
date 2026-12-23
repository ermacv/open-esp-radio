//! The transmit leaves' procedures on the journal of register accesses:
//! the power attenuation, the TX capacitance's search and its root, the
//! power control point, the TX power, the power detector's reference
//! codes, the TX DC offset and the TX DC through the power detector. The
//! hardware's answers they run over, each procedure's declared longest run
//! against a run that spins long ([`bounds`]), and the order of every
//! procedure's writes, its tables and thresholds and its faults
//! ([`order`]).

use oer_portable_machine_model::{Answers, AsWritten, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::Comparator;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::Measurement;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::TxDcMeasurement;
use oer_soc_espressif_esp32s31_testing_models::phy::baseband::TxDcScript;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Conversion;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Samples;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::Sar;
use oer_soc_espressif_esp32s31_testing_models::phy::power_detector::SarScript;

use crate::journal_runs::{self as runs, marked, same, settle, vendor_force, work_mode};
use crate::{
    analog::pbus::{PbusPath, Selector},
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    tx::calibration::PhyTxCalibrationParameters,
};

type Hardware<'a, 'b, A> =
    SensedHardware<'a, JournalPlacement<'b, A, oer_portable_machine_model::Unmarked>>;

/// The models of the transmit path's runs.
type Devices = PhyDevices<AsWritten>;

/// A SAR sample that moves with each read (made up for a test).
const MOVING: Samples = Samples::Cycling {
    base: 0x0f0,
    step: 37,
    period: 211,
};

/// The models of the transmit path: the SAR and the TX DC measurement
/// ready as `ready` says, the SAR's sample moving with each read, the I
/// comparator high at every third read and the Q at two of every five,
/// PBUS as `pbus` says, every analog host idle and the synthesizer ready
/// at once.
fn devices(ready: Conversion, pbus: PbusScript) -> Devices {
    sampled(ready, MOVING, pbus)
}

/// As [`devices`], the SAR's sample as `samples` says.
fn sampled(ready: Conversion, samples: Samples, pbus: PbusScript) -> Devices {
    let mut devices = PhyDevices::new(pbus, WifiBaseband::Enabled, AsWritten);
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.sar = Sar::new(SarScript { ready, samples });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: match ready {
            Conversion::After(reads) => Measurement::After(reads),
            Conversion::Never => Measurement::Never,
        },
        i: Comparator::Cycling {
            every: 3,
            from: 0,
            until: 1,
        },
        q: Comparator::Cycling {
            every: 5,
            from: 0,
            until: 2,
        },
    });
    devices
}

const IDLE: PbusScript = PbusScript::Idle(HostIdle::AtFirstRead);

const ENVIRONMENT: PhyTxCalibrationParameters = PhyTxCalibrationParameters {
    dco: [0x101, 0x0ff, 0x102, 0x0fe],
};

const REFERENCE_CODES: [i16; 2] = [0x040, 0x180];

/// The reference codes of the requests whose powers lie low: with the
/// offset 360 the samples below 0x2000 reach the powers -42 to 78, densely
/// about 0 and 0x28 (with [`REFERENCE_CODES`] they begin at 26).
const LOW_REFERENCE_CODES: [i16; 2] = [0x040, 0x4000];

/// The chip's blocks over the models, marked.
type Marked<'h, 'a, A = Devices> = runs::Marked<'h, 'a, A>;

/// The vendor's SAR conversion (`phy_pwdet_tone_start`): the tone's first
/// path armed, 1 µs, the SAR's trigger, 2 µs, then its ready status polled;
/// ready, the arm cleared when `cleared` and the sample read. A tone's poll
/// reads up to forty times, 1 µs between, a reference's for one
/// observation settle of 20 µs: the counts and the holds are ours
/// (`READY_SAMPLES`, `READY_HOLD`, the observation settle). None: never
/// ready.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_tone_start`, which
/// spins on the ready field).
fn vendor_conversion<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    poll: crate::tx::sar::ReadyPoll,
    cleared: crate::tx::sar::ToneArm,
) -> Option<u16> {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::power_detector, system::owner::SharedPhyAccess, types::PhyTone,
    };
    hardware.set_power_detector_tone(PhyTone::Armed);
    settle(counter, 1);
    power_detector::trigger_sar(hardware);
    settle(counter, 2);
    let ready = match poll {
        crate::tx::sar::ReadyPoll::Tone => {
            let mut ready = false;
            for read in 1..=40 {
                if power_detector::sample_ready(hardware) {
                    ready = true;
                    break;
                }
                if read < 40 {
                    settle(counter, 1);
                }
            }
            ready
        }
        crate::tx::sar::ReadyPoll::Reference => {
            oer_portable_time_contracts_settle::settle(runs::poll(counter, 20), || {
                power_detector::sample_ready(hardware).then_some(())
            })
            .is_ok()
        }
    };
    if !ready {
        return None;
    }
    if cleared == crate::tx::sar::ToneArm::Cleared {
        hardware.set_power_detector_tone(PhyTone::Disarmed);
    }
    Some(power_detector::sample_sar(hardware))
}

/// The vendor's tone average (`phy_get_tone_sar_dout_`): `count`
/// conversions polled by `poll`, their sum over their count rounded down;
/// a conversion never ready ends it.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_get_tone_sar_dout_`).
fn vendor_average<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    count: u32,
    poll: crate::tx::sar::ReadyPoll,
    cleared: crate::tx::sar::ToneArm,
) -> Option<u16> {
    let mut sum = 0_u32;
    for _ in 0..count {
        sum += u32::from(vendor_conversion(counter, hardware, poll, cleared)?);
    }
    Some(u16::try_from(sum / count).expect("an average of samples"))
}

/// The vendor's TX calibration entry (`phy_txcal_debuge_mode_`): PBUS in
/// its debug mode, its fifteen force tests in order, one that runs out
/// ending it; then the TX clock on, the power detector enabled and its
/// circuit in the calibration mode. Whether it ended.
///
/// SOURCE: rev0 ROM `phy_txcal_debuge_mode_` (0x2f82_44fe).
fn vendor_entry<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    environment: PhyTxCalibrationParameters,
) -> bool {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::{pbus, power_detector},
        types::PhyClockPair,
    };
    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(hardware));
    for (selector, path, value) in debug_forces(environment) {
        if vendor_force(counter, hardware, selector, path, value).is_err() {
            return false;
        }
    }
    pbus::configure_tx_clock(hardware, PhyClockPair::Enabled);
    power_detector::configure_enabled(hardware);
    power_detector::configure_calibration_mode(hardware);
    true
}

/// The vendor's TX calibration exit (`phy_txcal_work_mode`): the tone
/// stopped, the TX clock off, its seven force tests each whatever the
/// others did, then PBUS back in its work mode.
///
/// SOURCE: rev0 ROM `phy_txcal_work_mode`.
fn vendor_exit<A: Answers>(counter: &runs::Marking<'_, A>, hardware: &mut Marked<'_, '_, A>) {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::pbus, system::owner::SharedPhyAccess, types::PhyClockPair,
    };
    hardware.stop_power_detector_tone();
    pbus::configure_tx_clock(hardware, PhyClockPair::Disabled);
    for (selector, path, value) in work_forces() {
        let _ended = vendor_force(counter, hardware, selector, path, value);
    }
    work_mode(counter, hardware);
}

/// The vendor's TX calibration entry's fifteen force tests, with the
/// environment's paths and codes.
///
/// SOURCE: rev0 ROM `phy_txcal_debuge_mode_` (0x2f82_44fe).
fn debug_forces(environment: PhyTxCalibrationParameters) -> [(Selector, PbusPath, u16); 15] {
    use PbusPath::{First, Second};
    use Selector::{Bb, DcoA, DcoB, Rfrx, RftxA, RftxB};
    let [a, b, c, d] = environment.dco;
    [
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
        // 0x1c0 with the TX path `phy_param[19]` = 0x1f.
        (RftxB, First, 0x1df),
        (DcoA, First, a),
        (DcoB, First, b),
        (DcoA, Second, c),
        (DcoB, Second, d),
    ]
}

/// The vendor's TX calibration exit's seven force tests, with the
/// environment's RX path.
///
/// SOURCE: rev0 ROM `phy_txcal_work_mode`.
fn work_forces() -> [(Selector, PbusPath, u16); 7] {
    use PbusPath::{First, Second};
    use Selector::{Bb, Rfrx, RftxA, RftxB};
    [
        (RftxA, First, 0),
        (RftxA, Second, 1),
        (RftxB, First, 0),
        (Rfrx, First, 0x40),
        (Rfrx, Second, u16::from(crate::analog::pbus::RX_PATH)),
        (Bb, First, 0x189),
        (Bb, Second, 0),
    ]
}

/// The vendor's write of an analog field `value`, its bus waits 20 µs
/// each, ours: whether it ended.
fn vendor_field<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    value: crate::analog::i2c::FieldValue,
) -> bool {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(hardware),
        value,
        runs::poll(counter, 20),
    )
    .is_ok()
}

/// The vendor's write of the TX capacitance's byte `value`, whole, its
/// bus waits 20 µs each, ours: whether it ended.
pub(super) fn vendor_byte<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    value: u8,
) -> bool {
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    analog_bus::write_byte(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(hardware),
        analog_bus::routed(crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::ADDRESS)
            .expect("a host serves the block"),
        value,
        runs::poll(counter, 20),
    )
    .is_ok()
}

/// The vendor's reference codes (`phy_pwdet_ref_code`): the power control
/// tone at 0x50 with the selector 0x80; the controls 0 and 0x5555, each
/// before an average of four conversions polled by `poll`; then 0xaaaa. A
/// conversion never ready ends it, the tone left: whether it ended.
///
/// SOURCE: rev0 ROM `phy_pwdet_ref_code`.
fn vendor_reference_codes<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    poll: crate::tx::sar::ReadyPoll,
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::power_detector::write_reference, system::owner::SharedPhyAccess,
    };
    hardware.configure_power_control_tone(0x80, 0x50);
    for control in [0, 0x5555] {
        write_reference(hardware, control);
        if vendor_average(counter, hardware, 4, poll, cleared).is_none() {
            return false;
        }
    }
    write_reference(hardware, 0xaaaa);
    true
}

/// The vendor's power control point (`phy_rfcal_pwrctrl`) over its
/// iterations at `tones`: each the power control tone at its attenuation
/// with `selector`, then two averages of two tone conversions; then the
/// tone stopped. A conversion never ready ends it, the tone left: whether
/// it ended.
///
/// SOURCE: rev0 ROM `phy_rfcal_pwrctrl`.
fn vendor_point<A: Answers>(
    counter: &runs::Marking<'_, A>,
    hardware: &mut Marked<'_, '_, A>,
    selector: u16,
    tones: &[u8],
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    use oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess;
    for &step in tones {
        hardware.configure_power_control_tone(selector, step);
        for _ in 0..2 {
            if vendor_average(
                counter,
                hardware,
                2,
                crate::tx::sar::ReadyPoll::Tone,
                cleared,
            )
            .is_none()
            {
                return false;
            }
        }
    }
    hardware.stop_power_detector_tone();
    true
}

/// A capacitance field of `bank` (0, the low; 1, the high) at `value`.
fn capacitance(bank: u8, value: u8) -> crate::analog::i2c::FieldValue {
    use crate::analog::i2c::analog_i2c::txrf::tx_capacitor_low::{
        TX_CAPACITOR_HIGH, TX_CAPACITOR_LOW,
    };
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(if bank == 0 {
        TX_CAPACITOR_LOW
    } else {
        TX_CAPACITOR_HIGH
    })
    .and_then(|field| field.place(value))
    .expect("a capacitance of four bits")
}

/// A SAR sample whose power, with [`LOW_REFERENCE_CODES`] and the offset 360,
/// is `power` in the attenuation's quarter units: the vendor's
/// `phy_tx_power_db` read back.
fn sample_of(power: i16) -> u16 {
    (0..0x2000)
        .find(|&sample| {
            crate::tx::calibration::phy_tx_power_db(sample, LOW_REFERENCE_CODES) >> 2 == power
        })
        .expect("a sample of that power")
}

/// Each procedure's declared longest run against a run that spins long:
/// every conversion ready at its poll's last read, every force test idle
/// at its window's last attempt, every point and attenuation iterating to
/// its limit.
pub(super) mod bounds {
    use super::*;
    use core::cell::Cell;

    /// A counter over a run's time, a microsecond a sample, that counts the
    /// settles it is
    /// asked for: each settle, hold and poll asks its limit once and takes
    /// at most one sample past it, so its run less that count is at most
    /// the sum of their limits.
    pub(in crate::target_port::journal_tests) struct Counting<'t> {
        time: &'t oer_portable_time_model::VirtualCounter,
        settles: Cell<u64>,
    }

    impl oer_portable_time_contracts_settle::SettleCounter for Counting<'_> {
        fn cycles(&self, limit: oer_portable_time_contracts_settle::SettleLimit) -> u32 {
            self.settles.set(self.settles.get() + 1);
            limit.micros()
        }
        fn sample(&self) -> u32 {
            self.time.sample()
        }
    }

    impl crate::wait::WaitTally for Counting<'_> {
        const COUNTS: bool = false;
        fn waited(&self, _kind: crate::wait::Waited, _asked: u64, _taken: u64) {}
        fn polled(
            &self,
            _kind: crate::wait::Polled,
            _reads: u32,
            _ready: crate::wait::Seen,
            _taken: u64,
        ) {
        }
    }

    /// `run` over the chip's blocks answering `answers`: its result and
    /// its spun microseconds, each settle's sample past its limit taken
    /// off.
    pub(in crate::target_port::journal_tests) fn spun<A: Answers, T>(
        answers: A,
        run: impl FnOnce(&Counting<'_>, &mut Hardware<'_, '_, A>, &mut PhyRecord) -> T,
    ) -> (T, u64) {
        let mut log = JournalLog::new(answers);
        let memories = RadioMemories::new(&mut log, 0);
        let counter = Counting {
            time: log.time(),
            settles: Cell::new(0),
        };
        let mut record = PhyRecord::CLEAN;
        let result = with_sensed_hardware(&log, memories, |hardware| {
            run(&counter, hardware, &mut record)
        })
        .expect("each memory holds its block's window");
        let micros = u64::from(counter.time.now()) - counter.settles.get();
        (result, micros)
    }

    /// A force test idle at its window's last read, 21 µs after its
    /// command.
    pub(in crate::target_port::journal_tests) fn slow_pbus() -> PbusScript {
        PbusScript::Idle(HostIdle::AfterEachCommand(
            oer_portable_time_values::Duration::from_micros(
                crate::wait::poll::OBSERVATION_MICROS + 1,
            ),
        ))
    }

    /// A conversion ready at its poll's last read.
    fn last_read() -> Conversion {
        Conversion::After(u32::from(crate::tx::sar::READY_SAMPLES) - 1)
    }

    /// Answers whose SAR samples stay at zero: a measured power never
    /// reaches its target, so every point and attenuation iterates to its
    /// limit.
    fn far(ready: Conversion, pbus: PbusScript) -> Devices {
        sampled(ready, Samples::Constant(0), pbus)
    }

    #[test]
    fn a_tone_conversion_spins_within_its_bound() {
        let bound = crate::tx::sar::TONE_CONVERSION_BOUND.as_micros();
        let (result, micros) = spun(
            far(Conversion::Never, IDLE),
            |counter, registers, record| {
                let converted = crate::tx::sar::convert::<_, _>(
                    counter,
                    registers,
                    crate::tx::sar::ReadyPoll::Tone,
                    crate::tx::sar::ToneArm::Kept,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxCap,
                );
                (converted, *record)
            },
        );
        let (result, record) = result;
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxCap, crate::record::Cause::SarReady))
        );
        // The never-ready poll is the longest: it takes the bound whole.
        assert_eq!(micros, bound);
    }

    #[test]
    fn a_reference_conversion_spins_within_its_bound() {
        let bound = crate::tx::sar::REFERENCE_CONVERSION_BOUND.as_micros();
        let (result, micros) = spun(
            far(Conversion::Never, IDLE),
            |counter, registers, record| {
                let converted = crate::tx::sar::convert::<_, _>(
                    counter,
                    registers,
                    crate::tx::sar::ReadyPoll::Reference,
                    crate::tx::sar::ToneArm::Kept,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxPowerDetector,
                );
                (converted, *record)
            },
        );
        let (result, record) = result;
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((WaitSite::TxPowerDetector, crate::record::Cause::SarReady))
        );
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_environment_s_two_ends_spin_within_their_bounds() {
        let enter = crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros();
        let exit = crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros();
        let (result, micros) = spun(
            far(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::calibration::enter_tx_calibration(
                    counter,
                    registers,
                    ENVIRONMENT,
                    record,
                    WaitSite::TxCapEnvironment,
                )
            },
        );
        assert_eq!(result, Ok(()));
        assert!(micros <= enter, "{micros} µs > {enter} µs");
        let (result, micros) = spun(
            far(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::calibration::exit_tx_calibration::<_>(
                    counter,
                    registers,
                    record,
                    WaitSite::TxCapEnvironment,
                )
            },
        );
        assert_eq!(result, Ok(()));
        assert!(micros <= exit, "{micros} µs > {exit} µs");
    }

    #[test]
    fn the_power_attenuation_spins_within_its_bound() {
        let bound = crate::tx::calibration::POWER_ATTENUATION_BOUND.as_micros();
        let request = crate::tx::calibration::PhyPowerAttenuationRequest {
            tone_selector: crate::hardware::ToneSelector::Calibration,
            initial_attenuation: 40,
            target_power: 0x28,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(far(last_read(), IDLE), |counter, registers, record| {
            crate::tx::calibration::power_attenuation::<_>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxCap,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_capacitance_search_spins_within_its_bound() {
        let bound = crate::tx::calibration::TX_CAP_SEARCH_BOUND.as_micros();
        let request = crate::tx::calibration::PhyTxCapSearchRequest {
            tone_selector: crate::hardware::ToneSelector::Calibration,
            attenuation: 40,
        };
        let (result, micros) = spun(devices(last_read(), IDLE), |counter, registers, record| {
            crate::tx::calibration::tx_cap_search::<_>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxCap,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_power_control_point_spins_within_its_bound() {
        let bound = crate::tx::power::POWER_CONTROL_POINT_BOUND.as_micros();
        let request = crate::tx::power::PhyPowerControlPointRequest {
            target: 52,
            tone_selector: crate::hardware::ToneSelector::Calibration,
            base_attenuation: 20,
            initial_serial_error: 4,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(far(last_read(), IDLE), |counter, registers, record| {
            crate::tx::power::power_control_point::<_>(
                counter,
                registers,
                request,
                record,
                WaitSite::TxPower,
            )
        });
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_power_spins_within_its_bound_in_both_modes() {
        let bound = crate::tx::power::TX_POWER_BOUND.as_micros();
        let parameters = crate::tx::power::PhyTxPowerParameters {
            environment: ENVIRONMENT,
            capacitance: [0x10, 0x11, 0x12, 0x13, 0x14, 0x15],
            initial_attenuation: 40,
            reference_codes: REFERENCE_CODES,
        };
        for mode in [
            crate::tx::power::PhyTxPowerMode::Wifi,
            crate::tx::power::PhyTxPowerMode::Bluetooth,
        ] {
            let (result, micros) = spun(
                far(last_read(), slow_pbus()),
                |counter, registers, record| {
                    let mut place = crate::tx::power::PhyTxPowerOutcome::UNMEASURED;
                    crate::tx::power::tx_power::<_>(
                        counter,
                        registers,
                        &parameters,
                        mode,
                        &mut place,
                        record,
                        WaitSite::TxPower,
                    )
                    .map(|_| ())
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }

    #[test]
    fn the_reference_codes_spin_within_their_bound() {
        let bound = crate::tx::power_detector::PWDET_BOUND.as_micros();
        let (result, micros) = spun(
            devices(Conversion::After(3), slow_pbus()),
            |counter, registers, record| {
                crate::tx::power_detector::pwdet::<_>(
                    counter,
                    registers,
                    ENVIRONMENT,
                    record,
                    WaitSite::TxPowerDetector,
                )
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= bound, "{micros} µs > {bound} µs");
    }

    #[test]
    fn the_tx_dc_offset_spins_within_its_bound_in_both_graphs() {
        let bound = crate::tx::dc_offset::TX_DC_BOUND.as_micros();
        for mode in [
            crate::tx::dc_offset::PhyTxDcMode::Wifi,
            crate::tx::dc_offset::PhyTxDcMode::Bluetooth,
        ] {
            let (result, micros) = spun(
                devices(Conversion::After(3), slow_pbus()),
                |counter, registers, record| {
                    let mut place = crate::tx::dc_offset::TxDc::UNMEASURED;
                    crate::tx::dc_offset::tx_dc::<_>(
                        counter,
                        registers,
                        mode,
                        &mut place,
                        record,
                        WaitSite::TxDcOffset,
                    )
                    .map(|_| ())
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }

    #[test]
    fn the_tx_dc_through_the_power_detector_spins_within_its_bounds() {
        let search = crate::tx::dc_power_detector::TX_DC_PWDET_SEARCH_BOUND.as_micros();
        let request = crate::tx::dc_power_detector::PhyTxDcPwdetSearchRequest {
            row: oer_portable_values_bounded::Index::constant::<0>(),
            initial: [0x100; 4],
        };
        let (result, micros) = spun(
            devices(last_read(), slow_pbus()),
            |counter, registers, record| {
                crate::tx::dc_power_detector::tx_dc_pwdet_search::<_, _>(
                    counter,
                    registers,
                    request,
                    &mut crate::tx::sar::Unwatched,
                    record,
                    WaitSite::TxDcPowerDetectorSearch,
                )
            },
        );
        assert!(result.is_ok(), "{result:?}");
        assert!(micros <= search, "{micros} µs > {search} µs");

        let bound = crate::tx::dc_power_detector::TX_DC_PWDET_BOUND.as_micros();
        for mode in [
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Wifi,
            crate::tx::dc_power_detector::PhyTxDcPwdetMode::Bluetooth,
        ] {
            let (result, micros) = spun(
                devices(last_read(), slow_pbus()),
                |counter, registers, record| {
                    let mut place =
                        crate::tx::dc_offset::TxDc::with_power_detector_rows([[0x100; 4]; 3]);
                    crate::tx::dc_power_detector::tx_dc_pwdet::<_, _>(
                        counter,
                        registers,
                        &mut place,
                        mode,
                        &mut crate::tx::sar::Unwatched,
                        record,
                        WaitSite::TxDcPowerDetector,
                    )
                },
            );
            assert!(result.is_ok(), "{mode:?}: {result:?}");
            assert!(micros <= bound, "{mode:?}: {micros} µs > {bound} µs");
        }
    }

    /// Each declared bound is its exact sum, written out from the counts
    /// and limits it names: a force test's 20 µs, a tone conversion's
    /// 1 + 2 + 39, a reference conversion's 1 + 2 + 20, a field write's
    /// four observation settles and a byte write's two.
    /// The TX IQ's procedures against their declared bounds: every power
    /// far from the search's target, so the search takes its six
    /// iterations.
    #[test]
    fn the_tx_iq_s_procedures_spin_within_their_bounds() {
        use crate::tx::iq::*;
        use oer_soc_espressif_esp32s31_hal::types::{PhyClockPair, TxIqMismatchPolarity};
        let slow = || far(last_read(), slow_pbus());
        let (result, micros) = spun(slow(), |counter, registers, record| {
            tx_iq_linear_power::<_>(
                counter,
                registers,
                REFERENCE_CODES,
                crate::tx::sar::ToneArm::Cleared,
                record,
                WaitSite::TxIq,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_LINEAR_POWER_BOUND.as_micros(), "{micros}");
        let mismatch = PhyTxIqMisPowerRequest {
            polarity: TxIqMismatchPolarity::Normal,
            attenuation: 0x30,
            selector: crate::hardware::ToneSelector::Calibration,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(slow(), |counter, registers, record| {
            tx_iq_mis_power::<_>(counter, registers, mismatch, record, WaitSite::TxIq)
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_MIS_POWER_BOUND.as_micros(), "{micros}");
        let cover = PhyTxIqCoverRequest {
            attenuation: 0x30,
            selector: crate::hardware::ToneSelector::Calibration,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(slow(), |counter, registers, record| {
            tx_iq_cover::<_>(counter, registers, cover, record, WaitSite::TxIq)
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_COVER_BOUND.as_micros(), "{micros}");
        let (result, micros) = spun(slow(), |counter, registers, record| {
            tx_iq_loopback(
                counter,
                registers,
                PhyClockPair::Enabled,
                record,
                WaitSite::TxIqField,
            )
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_LOOPBACK_BOUND.as_micros(), "{micros}");
        for variant in [
            PhyTxIqCalibrationVariant::Initial,
            PhyTxIqCalibrationVariant::Loopback,
        ] {
            let (result, micros) = spun(slow(), |counter, registers, record| {
                tx_iq_calibration::<_, _>(
                    counter,
                    registers,
                    PhyTxIqCalibrationRequest {
                        variant,
                        environment: ENVIRONMENT,
                        attenuation: 0x40,
                        selector: crate::hardware::ToneSelector::Calibration,
                        reference_codes: REFERENCE_CODES,
                    },
                    record,
                )
            });
            assert!(result.is_ok(), "{variant:?}");
            assert!(
                micros <= TX_IQ_CALIBRATION_BOUND.as_micros(),
                "{variant:?}: {micros}"
            );
        }
        let parameters = PhyTxIqInitParameters {
            capacitance: [0x11, 0x12, 0x13, 0x14, 0x15, 0x16],
            channel_6_dcode: [0x21, 0x1e],
            initial_attenuation: 0x50,
            environment: ENVIRONMENT,
            reference_codes: REFERENCE_CODES,
        };
        let (result, micros) = spun(slow(), |counter, registers, record| {
            let mut place = crate::tx::iq::PhyTxIqInitOutcome::UNMEASURED;
            tx_iq_init::<_, _>(counter, registers, &parameters, &mut place, record).map(|_| ())
        });
        assert!(result.is_ok());
        assert!(micros <= TX_IQ_INIT_BOUND.as_micros(), "{micros}");
    }

    #[test]
    fn each_bound_is_its_exact_sum() {
        use crate::tx::{calibration, dc_offset, dc_power_detector, power, power_detector, sar};
        let micros = |bound: oer_portable_time_values::Duration| bound.as_micros();
        let tone = 1 + 2 + 39;
        assert_eq!(micros(sar::TONE_CONVERSION_BOUND), tone);
        assert_eq!(micros(sar::REFERENCE_CONVERSION_BOUND), 1 + 2 + 20);
        let enter = 15 * 20;
        let exit = 7 * 20 + 1 + 2;
        assert_eq!(micros(calibration::ENTER_TX_CALIBRATION_BOUND), enter);
        assert_eq!(micros(calibration::EXIT_TX_CALIBRATION_BOUND), exit);
        assert_eq!(
            micros(calibration::POWER_ATTENUATION_BOUND),
            6 * (2 + 2 * tone)
        );
        // Eight and fourteen candidates, each a field write and a
        // conversion; each bank's best written.
        assert_eq!(
            micros(calibration::TX_CAP_SEARCH_BOUND),
            (8 + 14) * (4 * 20 + tone) + 2 * 4 * 20
        );
        let point = 10 * 4 * tone;
        assert_eq!(micros(power::POWER_CONTROL_POINT_BOUND), point);
        // Three channels, each its table frequency (1 + 10 + 9 999), its
        // byte write and its point; the two reference codes' two
        // measurements of two conversions; the first channel's frequency
        // and byte again after them.
        assert_eq!(
            micros(power::TX_POWER_BOUND),
            enter
                + exit
                + 3 * ((1 + 10 + 9_999) + 2 * 20 + point)
                + 2 * 4 * tone
                + (1 + 10 + 9_999)
                + 2 * 20
        );
        assert_eq!(
            micros(power_detector::PWDET_BOUND),
            enter + exit + 2 * 4 * (1 + 2 + 20)
        );
        // Eleven force tests in, five gains of three, twelve iterations of
        // two force tests, 2 µs and the ready poll's 20, two and 5 µs; seven
        // out and the work mode's two settles.
        let gain = 3 * 20 + 12 * (2 * 20 + 2 + 20) + 2 * 20 + 5;
        assert_eq!(
            micros(dc_offset::TX_DC_BOUND),
            11 * 20 + 5 * gain + 7 * 20 + 1 + 2
        );
        // Two components of at most six fits of three points, each
        // measurement four force tests, 10 µs and two conversions; the
        // commit's four force tests.
        let search = 2 * (6 * 3) * (4 * 20 + 10 + 2 * tone) + 4 * 20;
        assert_eq!(micros(dc_power_detector::TX_DC_PWDET_SEARCH_BOUND), search);
        // Bluetooth's entry: 5 + 3 + 11 + 2 force tests and the tone's
        // 1 µs; three rows of two force tests and the search; nine force
        // tests out and the work mode's two settles.
        assert_eq!(
            micros(dc_power_detector::TX_DC_PWDET_BOUND),
            21 * 20 + 1 + 3 * (2 * 20 + search) + 9 * 20 + 1 + 2
        );
    }
}

mod calibration;
mod chain;
mod dc_offset;
mod dc_power_detector;
pub(super) mod iq;
mod port;
mod power;
mod power_detector;
mod sar;
