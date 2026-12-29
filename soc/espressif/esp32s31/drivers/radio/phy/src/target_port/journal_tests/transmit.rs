//! The transmit leaves' procedures on the journal of register accesses:
//! the power attenuation, the TX capacitance's search and its root, the
//! power control point, the TX power, the power detector's reference
//! codes, the TX DC offset and the TX DC through the power detector. The
//! hardware's answers they run over, and the order of every procedure's
//! writes, its tables and thresholds and its faults ([`order`]).

use oer_ip_espressif_fe_block::power_detector::DetectorReference;
use oer_ip_espressif_fe_model::frequency::FrequencyReadiness;
use oer_ip_espressif_fe_model::frequency::FrequencySynthesizer;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_fe_model::power_detector::Conversion;
use oer_ip_espressif_fe_model::power_detector::Samples;
use oer_ip_espressif_fe_model::power_detector::Sar;
use oer_ip_espressif_fe_model::power_detector::SarScript;
use oer_ip_espressif_fe_model::transmit_dc_offset::Comparator;
use oer_ip_espressif_fe_model::transmit_dc_offset::Measurement;
use oer_ip_espressif_fe_model::transmit_dc_offset::TxDcMeasurement;
use oer_ip_espressif_fe_model::transmit_dc_offset::TxDcScript;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Answers, JournalLog};
use oer_portable_time_values::Duration;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::radio::places::journal::JournalPlaces;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;

use crate::journal_runs::{self as runs, journalled, same, settle, vendor_force, work_mode};
use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    tx::calibration::PhyTxCalibrationParameters,
};
use oer_ip_espressif_fe_block::registers::pbus_command::{Path as PbusPath, Selector};

type Hardware<'a, 'b, A> = SensedHardware<
    'a,
    JournalPlaces<'b, A, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The models of the transmit path's runs.
type Devices = PhyDevices<FromFacts>;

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
    let mut devices = PhyDevices::new(pbus, WifiBaseband::Enabled, FromFacts);
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::After(0));
    devices.fe.sar = Sar::new(SarScript { ready, samples });
    devices.fe.tx_dc = TxDcMeasurement::new(TxDcScript {
        ready: match ready {
            Conversion::After(reads) => Measurement::After(reads),
            Conversion::StuckFrom(stuck) => Measurement::StuckFrom(stuck),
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
    dco: crate::TransmitDcPoints::of([0x101, 0x0ff, 0x102, 0x0fe]),
};

const REFERENCE_CODES: [i16; 2] = [0x040, 0x180];

/// The reference codes of the requests whose powers lie low: with the
/// offset 360 the samples below 0x2000 reach the powers -42 to 78, densely
/// about 0 and 0x28 (with [`REFERENCE_CODES`] they begin at 26).
const LOW_REFERENCE_CODES: [i16; 2] = [0x040, 0x4000];

/// The chip's blocks over the models.
type Journalled<'h, 'a, A = Devices> = runs::Journalled<'h, 'a, A>;

/// The vendor's SAR conversion (`phy_pwdet_tone_start`): the tone's first
/// path armed, 1 µs, the SAR's trigger, 2 µs, then its ready status polled;
/// ready, the arm cleared when `cleared` and the sample read. A tone's poll
/// reads up to forty times, 1 µs between, a reference's for one
/// observation settle of 20 µs: the counts and the holds are ours
/// (`READY_POLL`, the observation settle). None: never
/// ready.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_pwdet_tone_start`, which
/// spins on the ready field).
fn vendor_conversion<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    poll: crate::tx::sar::ReadyPoll,
    cleared: crate::tx::sar::ToneArm,
) -> Option<u16> {
    use oer_ip_espressif_fe_block::registers::tone_path_0_control::ToneEnableOrArm as PhyTone;

    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_power_detector_tone(PhyTone::Armed);
    settle(counter, Duration::from_micros(1));
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .trigger_power_detector_sar();
    settle(counter, Duration::from_micros(2));
    let ready = match poll {
        crate::tx::sar::ReadyPoll::Tone => {
            let mut ready = false;
            for read in 1..=40 {
                if oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                    .power_detector_ready()
                {
                    ready = true;
                    break;
                }
                if read < 40 {
                    settle(counter, Duration::from_micros(1));
                }
            }
            ready
        }
        crate::tx::sar::ReadyPoll::Reference => oer_portable_time_contracts_settle::settle(
            runs::poll(counter, Duration::from_micros(20)),
            || {
                oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
                    .power_detector_ready()
                    .then_some(())
            },
        )
        .is_ok(),
    };
    if !ready {
        return None;
    }
    if cleared == crate::tx::sar::ToneArm::Cleared {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .set_power_detector_tone(PhyTone::Disarmed);
    }
    Some(
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .power_detector_sar_sample()
            .get(),
    )
}

/// The vendor's tone average (`phy_get_tone_sar_dout_`): `count`
/// conversions polled by `poll`, their sum over their count rounded down;
/// a conversion never ready ends it.
///
/// SOURCE: ROM_REV0_PHY_POWER_DETECTOR (`phy_get_tone_sar_dout_`).
fn vendor_average<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    environment: PhyTxCalibrationParameters,
) -> bool {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair;

    crate::analog::pbus::debug_mode(hardware);
    for (selector, path, value) in debug_forces(environment) {
        if vendor_force(counter, hardware, selector, path, value).is_err() {
            return false;
        }
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .set_tx_clock_pair(PhyClockPair::Enabled);
    crate::hardware::configure_phy_power_detector_enabled(hardware);
    oer_soc_espressif_esp32s31_hal::radio::phy::power_detector::select_calibration_mode(hardware);
    true
}

/// The vendor's TX calibration exit (`phy_txcal_work_mode`): the tone
/// stopped, the TX clock off, its seven force tests each whatever the
/// others did, then PBUS back in its work mode.
///
/// SOURCE: rev0 ROM `phy_txcal_work_mode`.
fn vendor_exit<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
) {
    use oer_ip_espressif_fe_block::pbus::PhyClockPair;

    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .stop_power_detector_tone();
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus(hardware)
        .set_tx_clock_pair(PhyClockPair::Disabled);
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
    let [a, b, c, d] = environment
        .dco
        .codes()
        .map(oer_ip_espressif_fe_block::pbus_memory::DcCode::get);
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
        (Rfrx, Second, crate::analog::pbus::RX_PATH.forced()),
        (Bb, First, 0x189),
        (Bb, Second, 0),
    ]
}

/// The vendor's write of an analog field `value`, its bus waits 20 µs
/// each, ours: whether it ended.
fn vendor_field<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    value: crate::analog::i2c::FieldValue,
) -> bool {
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::write_field(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(hardware),
        value,
        runs::poll(counter, Duration::from_micros(20)),
    )
    .is_ok()
}

/// The vendor's write of the TX capacitance's byte `value`, whole, its
/// bus waits 20 µs each, ours: whether it ended.
pub(super) fn vendor_byte<A: Answers>(
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    value: u8,
) -> bool {
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    analog_bus::write_byte(
        oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(hardware),
        analog_bus::routed(crate::analog::i2c::analog_i2c::txrf::tx_stage_capacitors::ADDRESS)
            .expect("a host serves the block"),
        value,
        runs::poll(counter, Duration::from_micros(20)),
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    poll: crate::tx::sar::ReadyPoll,
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .configure_power_control_tone(
            crate::journal_runs::selector(0x80),
            crate::journal_runs::attenuation(0x50),
        );
    for control in [0, 0x5555].map(DetectorReference::new) {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .set_power_detector_reference(control);
        if vendor_average(counter, hardware, 4, poll, cleared).is_none() {
            return false;
        }
    }
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .set_power_detector_reference(DetectorReference::new(0xaaaa));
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
    counter: &runs::RunCounter<'_, A>,
    hardware: &mut Journalled<'_, '_, A>,
    selector: u16,
    tones: &[u8],
    cleared: crate::tx::sar::ToneArm,
) -> bool {
    for &step in tones {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
            .configure_power_control_tone(
                crate::journal_runs::selector(u32::from(selector)),
                crate::journal_runs::attenuation(step),
            );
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
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_baseband(hardware)
        .stop_power_detector_tone();
    true
}

/// A capacitance field of `bank` (0, the low; 1, the high) at `value`.
fn capacitance(bank: u8, value: u8) -> crate::analog::i2c::FieldValue {
    use crate::analog::i2c::analog_i2c::txrf::tx_stage_capacitors::{
        STAGE_1_CAPACITOR, STAGE_2_CAPACITOR,
    };
    oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(if bank == 0 {
        STAGE_1_CAPACITOR
    } else {
        STAGE_2_CAPACITOR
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
            crate::tx::calibration::phy_tx_power_db(
                oer_ip_espressif_fe_block::power_detector::SarCode::new(sample),
                crate::ReferenceCodes::halfwords(LOW_REFERENCE_CODES),
            )
            .quarters()
            .get()
                == power
        })
        .expect("a sample of that power")
}

/// A conversion whose SAR is never ready ends after its poll, a fault at the caller's site: a
/// tone's after forty reads a microsecond apart, a reference's within one observation.
#[test]
fn a_conversion_never_ready_ends_after_its_poll() {
    for (poll, site, longest) in [
        (crate::tx::sar::ReadyPoll::Tone, WaitSite::TxCap, 1 + 2 + 39),
        (
            crate::tx::sar::ReadyPoll::Reference,
            WaitSite::TxPowerDetector,
            1 + 2 + 20,
        ),
    ] {
        let log = JournalLog::new(sampled(Conversion::Never, Samples::Constant(0), IDLE));
        let mut record = PhyRecord::CLEAN;
        let result = with_sensed_hardware(&log, |hardware| {
            crate::tx::sar::convert::<_, _>(
                &log,
                hardware,
                poll,
                crate::tx::sar::ToneArm::Kept,
                &mut crate::tx::sar::Unwatched,
                &mut record,
                site,
            )
        });
        assert_eq!(result, Err(PhyFault));
        assert_eq!(
            record.last_cause(),
            Some((site, crate::record::Cause::SarReady))
        );
        // Each hold and poll takes one sample past its limit at most.
        let asked = log
            .entries()
            .iter()
            .filter(|entry| matches!(entry, oer_portable_machine_model::Entry::Asked(_)))
            .count() as u64;
        assert_eq!(log.time().now().as_micros() - asked, longest, "{site:?}");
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
