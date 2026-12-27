//! Today's close and wake, run on the journal of register accesses over
//! the devices' models.

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_portable_machine_model::{Answers, AsWritten, JournalLog, compare_runs};
use oer_portable_time_values::Instant;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Address;
use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::analog_i2c;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use super::radio_lifecycle;

use crate::journal_runs::{self as runs, RunCounter};
use crate::{PhyConfig, PhyState};

/// Poll `future` to its end.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..100_000 {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
    }
    panic!("the operation ends within its polls");
}

/// What today's close and wake ended in.
#[derive(Debug, Eq, PartialEq)]
struct Outcomes {
    closed: Result<(), super::PhyFault>,
    woken: Result<(), super::PhyFault>,
}

/// Run today's close (the temperature observation, `phy_close_rf`, the
/// sensor's release) and wake (`phy_wakeup_init`) in the order the owner's
/// guards run them, over the chip's blocks added to `log`.
fn close_and_wake<A: Answers>(log: &mut JournalLog<A>) -> Outcomes {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = RunCounter::new(log);
    let mut state = PhyState::new(PhyConfig::production());
    with_sensed_hardware(log, memories, |hardware| {
        let closed = radio_lifecycle::observe_temperature_with_hal(&timer, hardware, &mut state)
            .and_then(|()| {
                radio_lifecycle::execute_rf_close_with_hal::<_>(
                    &timer,
                    hardware,
                    state.record_mut(),
                )
            });
        let woken = run(radio_lifecycle::execute_rf_wake_with_hal(
            &timer,
            hardware,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        ));
        Outcomes { closed, woken }
    })
    .expect("each memory holds its block's window")
}

/// Today's wake alone, over the chip's blocks added to `log`.
fn wake<A: Answers>(log: &mut JournalLog<A>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = RunCounter::new(log);
    let mut state = PhyState::new(PhyConfig::production());
    let woken = with_sensed_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal(
            &timer,
            hardware,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        ))
    })
    .expect("each memory holds its block's window");
    assert_eq!(woken, Ok(()));
}

/// The analog registers as written, but the SDM's sample, which reads
/// stable at once.
struct SdmStable(AnalogAsWritten);

impl AnalogSpace for SdmStable {
    fn written(&self, address: Address, byte: u8, now: oer_portable_machine_model::RunInstant) {
        self.0.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: oer_portable_machine_model::RunInstant) -> u8 {
        if address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address() {
            crate::analog::i2c::PHY_I2C_SDM_STABLE_VALUE
        } else {
            self.0.answer(address, now)
        }
    }
}

/// The models of a run whose every wait is over at its first read.
type Devices = PhyDevices<AsWritten, SdmStable>;

/// Every wait over at its first read: the hosts and PBUS idle, the
/// baseband enabled, the synthesizer ready and the SDM's sample stable at
/// once.
fn ready_at_once() -> Devices {
    frequency_ready(FrequencyReadiness::After(0))
}

/// As [`ready_at_once`], the synthesizer ready as `ready` says.
fn frequency_ready(ready: FrequencyReadiness) -> Devices {
    with_frequency(
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AtFirstRead),
                SdmStable(AnalogAsWritten::behind_the_sensor_s_power_on()),
            ),
            AsWritten,
        ),
        ready,
    )
}

/// `devices` with the synthesizer ready as `ready` says.
fn with_frequency(mut devices: Devices, ready: FrequencyReadiness) -> Devices {
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, ready);
    devices
}

#[test]
fn todays_close_and_wake_run_end_to_end_on_the_journal() {
    let mut log = JournalLog::new(ready_at_once());
    let outcomes = close_and_wake(&mut log);
    assert_eq!(
        outcomes,
        Outcomes {
            closed: Ok(()),
            woken: Ok(()),
        }
    );
    assert!(!log.accesses().is_empty());
}

#[test]
fn two_runs_of_the_same_path_over_the_same_answers_make_the_same_journal() {
    let difference = compare_runs(
        ready_at_once,
        |log| {
            close_and_wake(log);
        },
        |log| {
            close_and_wake(log);
        },
    );
    assert_eq!(difference, None);
}

#[test]
fn the_comparison_names_the_first_access_where_two_paths_part() {
    let mut log = JournalLog::new(ready_at_once());
    close_and_wake(&mut log);
    let close_first = log.entries();
    let mut log = JournalLog::new(ready_at_once());
    wake(&mut log);
    let wake_first = log.entries();
    let difference = compare_runs(
        ready_at_once,
        |log| {
            close_and_wake(log);
        },
        wake,
    )
    .expect("a close's first access is not a wake's");
    assert_eq!(
        difference.index,
        oer_portable_machine_model::EntryIndex::new(0)
    );
    assert_eq!(difference.first, close_first.first().copied());
    assert_eq!(difference.second, wake_first.first().copied());
}

/// Run `body` over the chip's blocks added to `log`, on the run's counter.
fn on<A: Answers, R>(
    log: &mut JournalLog<A>,
    body: impl FnOnce(
        &RunCounter<'_, A>,
        &mut oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
            '_,
            oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<
                '_,
                A,
                oer_portable_machine_model::Unmarked,
            >,
            oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
        >,
    ) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = RunCounter::new(log);
    with_sensed_hardware(log, memories, |hardware| body(&timer, hardware))
        .expect("each memory holds its block's window")
}

/// The close's observation is the temperature procedure's, at its own
/// site.
#[test]
fn the_close_observes_the_temperature_through_its_procedure() {
    let difference = compare_runs(
        ready_at_once,
        |log| {
            let mut state = PhyState::new(PhyConfig::production());
            let observed = on(log, |timer, hardware| {
                radio_lifecycle::observe_temperature_with_hal(timer, hardware, &mut state)
            });
            assert!(observed.is_ok());
        },
        |log| {
            let mut record = crate::record::PhyRecord::CLEAN;
            let observed = on(log, |timer, hardware| {
                crate::analog::temperature::temperature(
                    timer,
                    hardware,
                    &mut record,
                    crate::record::WaitSite::CloseTemperature,
                )
            });
            assert!(observed.is_ok());
        },
    );
    assert_eq!(difference, None);
}

/// The close's edges in the vendor's order (`phy_close_rf`), each an
/// operation of the HAL or a bus write with its literal address and value;
/// the PMU's immediate ties written zero inside `phy_xpd_rf_new`.
///
/// SOURCE: BLOB_LIBPHY_PHY_CLOSE_RF, BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907.
fn vendor_close<A: Answers>(log: &mut JournalLog<A>) {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::{agc, analog_i2c as rf, clock, frequency, i2c},
        types::{PhyBbpllCalibration, PhyFrequencyControl},
    };
    let mut record = crate::record::PhyRecord::CLEAN;
    let written = on(log, |timer, hardware| {
        let mut bus = |hardware: &mut _, byte, value| {
            crate::analog::i2c::write_byte(
                timer,
                hardware,
                byte,
                value,
                &mut record,
                crate::record::WaitSite::CloseI2c,
            )
        };
        frequency::set_hardware_control(hardware, PhyFrequencyControl::Software);
        // `phy_dis_hw_set_freq`'s tail call: `ets_delay_us(2)`.
        crate::wait::short_settle(timer, crate::wait::SETTLE_TWO_MICROS);
        agc::disable(hardware);
        clock::clear_rf_baseband_control(hardware);
        crate::wait::short_settle(timer, crate::wait::SETTLE_ONE_MICRO);
        bus(
            hardware,
            routed_byte!(analog_i2c::bbtop::rf_close_control::ADDRESS),
            0x07,
        )?;
        rf::power_off_rf_circuits(hardware);
        rf::clear_immediate_clock_power(hardware);
        clock::close_frontend_baseband(hardware);
        i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Enabled);
        bus(
            hardware,
            routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS),
            0x77,
        )?;
        bus(
            hardware,
            routed_byte!(analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS),
            0x77,
        )
    });
    assert_eq!(written, Ok(()));
}

#[test]
fn the_close_s_order_is_the_vendor_s() {
    let difference = compare_runs(
        ready_at_once,
        |log| {
            let mut record = crate::record::PhyRecord::CLEAN;
            let closed = on(log, |timer, hardware| {
                radio_lifecycle::execute_rf_close_with_hal::<_>(timer, hardware, &mut record)
            });
            assert_eq!(closed, Ok(()));
        },
        vendor_close,
    );
    assert_eq!(difference, None);
}

/// The wake's reset of the analog master over hosts idle as `idle` says:
/// its result, the commands (the control-word writes, here the reset's
/// pulses) the master saw and the record.
fn master_reset(idle: HostIdle) -> (Result<(), super::PhyFault>, usize, crate::record::PhyRecord) {
    let mut log = JournalLog::new(PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(idle),
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        ),
        AsWritten,
    ));
    let mut record = crate::record::PhyRecord::CLEAN;
    let reset = on(&mut log, |timer, hardware| {
        radio_lifecycle::reset_wake_i2c_master(timer, hardware, &mut record)
    });
    (reset, log.answers().analog.commands(), record)
}

/// An idle host is left as it is: no reset pulse.
#[test]
fn the_wake_s_master_reset_pulses_no_idle_host() {
    assert_eq!(
        master_reset(HostIdle::AtFirstRead),
        (Ok(()), 0, crate::record::PhyRecord::CLEAN)
    );
}

/// Hosts busy for the run's first microsecond: the first is pulsed and
/// waited for, the second, read after it, is idle and left.
#[test]
fn the_wake_s_master_reset_pulses_a_busy_host_and_waits_for_it() {
    assert_eq!(
        master_reset(HostIdle::After(
            oer_portable_time_values::Duration::from_micros(1)
        )),
        (Ok(()), 1, crate::record::PhyRecord::CLEAN)
    );
}

/// A host busy after its pulse ends the reset at that host, the edge timed
/// out, the second host not pulsed; the record keeps the host.
#[test]
fn a_host_busy_after_its_reset_pulse_ends_the_reset_at_that_host() {
    let (reset, pulses, record) = master_reset(HostIdle::Never);
    assert_eq!((reset, pulses), (Err(super::PhyFault), 1));
    assert_eq!(record.count(), 1);
    assert_eq!(
        record.last().map(|last| (last.site, last.transaction)),
        Some((
            crate::record::WaitSite::WakeMasterReset,
            crate::record::Transaction::MasterReset(
                oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Host::Host0
            )
        ))
    );
}

/// The master's reset takes its hosts in the vendor's order: host 0's
/// busy read, its pulse and its wait, then host 1's read. Busy for the
/// run's first 3 µs, host 0 is pulsed and waited for; host 1, read after
/// it, is idle.
///
/// SOURCE: ROM_REV0_PHY_I2C (`phy_i2c_master_reset` at `0x2f8260d0`: the
/// read of `I2C0_CTRL` at +0x16 and its busy branch at +0x1e to the pulse
/// at +0x5e and the poll at +0x66, the jump back to +0x22; the read of
/// `I2C1_CTRL` at +0x26, its pulse at +0x36 and its poll at +0x3e;
/// `cargo blobray function-records` over the rev0 ROM).
#[test]
fn the_wake_s_master_reset_takes_host_0_then_host_1() {
    use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::{
        Host, pulse_master_reset, sample_master_reset_busy,
    };
    let devices = || {
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::After(
                    oer_portable_time_values::Duration::from_micros(3),
                )),
                AnalogAsWritten::behind_the_sensor_s_power_on(),
            ),
            AsWritten,
        )
    };
    let difference = compare_runs(
        devices,
        |log| {
            let mut record = crate::record::PhyRecord::CLEAN;
            assert_eq!(
                on(log, |timer, hardware| {
                    radio_lifecycle::reset_wake_i2c_master(timer, hardware, &mut record)
                }),
                Ok(())
            );
            assert_eq!(record, crate::record::PhyRecord::CLEAN);
        },
        |log| {
            on(log, |counter, hardware| {
                let _busy = sample_master_reset_busy(hardware, Host::Host0);
                pulse_master_reset(hardware, Host::Host0);
                // The vendor polls host 0 until idle, with no bound
                // (+0x66…+0x6e); the bound is ours: 20 µs, the worst direct
                // wait the W2 measurements on s31-a saw (18.6 µs), as
                // `wait::poll::OBSERVATION` names it.
                let idle =
                    oer_portable_time_contracts_settle::settle(runs::poll(counter, 20), || {
                        (!sample_master_reset_busy(hardware, Host::Host0)).then_some(())
                    });
                assert_eq!(idle, Ok(()));
                let _busy = sample_master_reset_busy(hardware, Host::Host1);
            });
        },
    );
    assert_eq!(difference, None);
}

/// The wake ends with the synthesizer at the channel it is handed: its
/// control word's channel index is the channel's.
#[test]
fn the_wake_restores_the_state_s_channel() {
    let mut log = JournalLog::new(ready_at_once());
    wake(&mut log);
    let channel = crate::channel::REGISTRATION_CHANNEL;
    assert_eq!(
        log.answers().fe.frequency.channel_index(),
        Some(channel.frequency.index().to_u8())
    );
}

/// Today's wake alone over `devices`, its result.
fn woken(devices: Devices) -> Result<(), super::PhyFault> {
    let mut log = JournalLog::new(devices);
    let mut state = PhyState::new(PhyConfig::production());
    on(&mut log, |timer, hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal(
            timer,
            hardware,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        ))
    })
}

/// The wake's wait for the frequency reads it again after its cadence
/// while its 20 µs last: ready at the second read, the wake ends done;
/// never ready, with its fault.
#[test]
fn the_wake_s_frequency_wait_reads_again_within_its_deadline() {
    assert_eq!(woken(frequency_ready(FrequencyReadiness::After(1))), Ok(()));
    assert_eq!(
        woken(frequency_ready(FrequencyReadiness::Never)),
        Err(super::PhyFault)
    );
}

/// A timer at the end of its range: every deadline after it overflows.
struct AtEnd<'t, A: Answers>(RunCounter<'t, A>);

impl<A: Answers> oer_portable_time_contracts_clock::Clock for AtEnd<'_, A> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::MAX)
    }
}

impl<A: Answers> oer_portable_time_contracts_clock::Timer for AtEnd<'_, A> {
    fn wait_until(&self, _: Instant) -> impl Future<Output = ()> {
        core::future::ready(())
    }
}

impl<A: Answers> oer_portable_time_contracts_settle::SettleCounter for AtEnd<'_, A> {
    type Counter = oer_portable_machine_model::RunSteps;
    fn begin(
        &self,
        ask: oer_portable_time_contracts_settle::Ask,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.0.begin(ask)
    }
    fn cycles(
        &self,
        limit: oer_portable_time_contracts_settle::SettleLimit,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.0.cycles(limit)
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.0.sample()
    }
}

impl<A: Answers> crate::wait::WaitTally for AtEnd<'_, A> {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: crate::wait::Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: crate::wait::PollSpan,
    ) {
    }
}

/// The wake's second I2C stage spins its observation settles and reads no
/// timer: under a timer whose every deadline overflows, its pairs all
/// reach the bus, host zero's byte then host one's, and the wake ends
/// later, at the frequency wait's deadline.
#[test]
fn the_wake_s_second_i2c_stage_reads_no_timer() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{OnTheBus, ReadWrite, bus_view};
    let mut log = JournalLog::new(with_frequency(
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AfterEachCommand(
                    oer_portable_time_values::Duration::from_micros(2),
                )),
                SdmStable(AnalogAsWritten::behind_the_sensor_s_power_on()),
            ),
            AsWritten,
        ),
        FrequencyReadiness::After(0),
    ));
    let mut state = PhyState::new(PhyConfig::production());
    let parameters = state.rf_init_parameter_snapshot();
    let memories = RadioMemories::new(&mut log, 0);
    let woken = {
        let log = &log;
        let timer = AtEnd(RunCounter::new(log));
        with_sensed_hardware(log, memories, |hardware| {
            run(radio_lifecycle::execute_rf_wake_with_hal(
                &timer,
                hardware,
                &mut state,
                crate::channel::REGISTRATION_CHANNEL,
            ))
        })
        .expect("each memory holds its block's window")
    };
    assert_eq!(woken, Err(super::PhyFault));
    let written: std::vec::Vec<(Address, u8)> = bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            oer_portable_machine_model::Entry::Mark(OnTheBus::Command(command))
                if command.direction == ReadWrite::Write =>
            {
                Some((command.address, command.byte))
            }
            _ => None,
        })
        .collect();
    let pairs: std::vec::Vec<(Address, u8)> = crate::analog::i2c::StageTwoPair::every()
        .map(|index| parameters.initialization_stage_two_pair(index))
        .flat_map(|pair| [pair.host_0, pair.host_1])
        .collect();
    assert_eq!(pairs.len(), 44, "the stage's 22 pairs");
    assert!(
        written
            .windows(pairs.len())
            .any(|window| window == &pairs[..]),
        "the stage's pairs in order on the bus"
    );
}

/// Where an access went, and which way.
type Place = (
    oer_portable_machine_model::Region,
    usize,
    oer_portable_machine_model::Direction,
);

/// The places of `log`'s accesses, in order.
fn places<A: Answers>(log: &JournalLog<A>) -> std::vec::Vec<Place> {
    log.accesses()
        .iter()
        .map(|access| {
            (
                access.region,
                usize::try_from(access.offset.get()).unwrap(),
                access.direction,
            )
        })
        .collect()
}

/// The places of the wake's three take-downs, innermost first, as the
/// vendor ends `phy_wakeup_init`: the frequency to the hardware, the BBPLL
/// calibration disabled, the forced TX/RX released, the baseband idle.
fn wake_take_downs() -> std::vec::Vec<Place> {
    let mut log = JournalLog::new(ready_at_once());
    on(&mut log, |timer, hardware| {
        write_wake_take_downs(timer, hardware)
    });
    places(&log)
}

/// The wake's three take-downs, written out.
fn write_wake_take_downs<
    P: oer_soc_espressif_esp32s31_hal::radio::phy::registers::RadioPlacement,
>(
    timer: &(impl oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally),
    hardware: &mut oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware<
        '_,
        P,
        oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
    >,
) {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::{frequency, i2c},
        types::{BasebandMode, PhyBbpllCalibration, PhyFrequencyControl},
    };
    frequency::set_hardware_control(hardware, PhyFrequencyControl::Hardware);
    i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Disabled);
    crate::analog::pbus::force_txrx::<_>(timer, hardware, crate::analog::pbus::ForceTxRx::Release);
    frequency::set_baseband_mode(hardware, BasebandMode::Idle);
}

/// The wake over `log`'s devices, from a new state: its answer and its record. However it ends, its
/// last accesses are the three take-downs, and each is down by its value.
fn wake_to_its_ends(
    log: &mut JournalLog<Devices>,
) -> (Result<(), super::PhyFault>, crate::record::PhyRecord) {
    let mut state = PhyState::new(PhyConfig::production());
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = RunCounter::new(log);
    let answer = with_sensed_hardware(log, memories, |hardware| {
        let answer = run(radio_lifecycle::execute_rf_wake_with_hal(
            &timer,
            hardware,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        ));
        assert!(
            places(log).ends_with(&wake_take_downs()),
            "the three take-downs end the wake"
        );
        state::leaves(log, || write_wake_take_downs(&timer, hardware));
        answer
    })
    .expect("each memory holds its block's window");
    (answer, *state.record())
}

/// The wake's three set-ups, outermost first: the baseband in calibration,
/// the forced TX/RX held, the frequency under software control.
fn wake_set_ups() -> std::vec::Vec<Place> {
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::frequency,
        types::{BasebandMode, PhyFrequencyControl},
    };
    let mut log = JournalLog::new(ready_at_once());
    on(&mut log, |timer, hardware| {
        frequency::set_baseband_mode(hardware, BasebandMode::Calibration);
        crate::analog::pbus::force_txrx::<_>(timer, hardware, crate::analog::pbus::ForceTxRx::Hold);
        frequency::set_hardware_control(hardware, PhyFrequencyControl::Software);
    });
    places(&log)
}

/// The wake writes the TX capacitance twice, as the vendor's: first as
/// `phy_set_chan_reg`'s `phy_set_txcap_reg` writes it (the channel
/// group's low nibble under `0xc0`), then as `phy_set_txcap_reset` writes
/// it (both nibbles of the group).
#[test]
fn the_wake_writes_the_tx_capacitance_as_txcap_reg_then_as_txcap_reset() {
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::{OnTheBus, ReadWrite, bus_view};
    let mut log = JournalLog::new(ready_at_once());
    let state = PhyState::new(PhyConfig::production());
    let capacitance = state.tx_results().capacitance().capacitance;
    wake(&mut log);
    let tuned = crate::channel::REGISTRATION_CHANNEL.frequency;
    let written: std::vec::Vec<u8> = bus_view(&log.entries())
        .into_iter()
        .filter_map(|(_, entry)| match entry {
            oer_portable_machine_model::Entry::Mark(OnTheBus::Command(command))
                if command.direction == ReadWrite::Write
                    && command.address == crate::channel::TX_CAP_ADDRESS =>
            {
                Some(command.byte)
            }
            _ => None,
        })
        .collect();
    // The second I2C stage's parallel pair writes the register first; the
    // channel's two writes are the wake's last.
    let first = crate::channel::tx_cap_value(tuned, capacitance);
    let reset = crate::channel::retained_tx_cap_value(tuned, capacitance);
    assert_ne!(first, reset, "the two values differ on these models");
    assert_eq!(
        written.get(written.len().saturating_sub(2)..),
        Some(&[first, reset][..])
    );
}

/// The wake on the models: its three set-ups first, its three
/// take-downs last, in the vendor's order.
#[test]
fn the_wake_opens_its_three_levels_first_and_closes_them_last() {
    let mut log = JournalLog::new(ready_at_once());
    assert_eq!(wake_to_its_ends(&mut log).0, Ok(()));
    let all = places(&log);
    assert!(all.starts_with(&wake_set_ups()), "the set-ups first");
}

/// The wake holds 2 µs right after its three set-ups, the frequency's
/// leaving the hardware last of them, before the master's reset: the
/// vendor's `ets_delay_us(2)` in `phy_wakeup_init`
/// (BLOB_LIBPHY_PHY_WAKEUP_INIT).
#[test]
fn the_wake_holds_two_microseconds_after_the_frequency_leaves_the_hardware() {
    let set_ups = wake_set_ups().len();
    let mut log = JournalLog::new(ready_at_once());
    wake(&mut log);
    let entries = log.entries();
    let mut accesses = 0;
    let after = entries.iter().position(|entry| {
        if matches!(entry, oer_portable_machine_model::Entry::Access(_)) {
            accesses += 1;
        }
        accesses == set_ups
    });
    let next_access = after.and_then(|at| {
        entries
            .get(at + 1..)
            .and_then(|rest| {
                rest.iter()
                    .position(|e| matches!(e, oer_portable_machine_model::Entry::Access(_)))
            })
            .map(|offset| at + 1 + offset)
    });
    let between: std::vec::Vec<_> = match (after, next_access) {
        (Some(at), Some(next)) => entries[at + 1..next].to_vec(),
        _ => std::vec::Vec::new(),
    };
    assert_eq!(
        between,
        [oer_portable_machine_model::Entry::Asked(
            oer_portable_machine_model::Asked::Hold(
                oer_portable_machine_model::RunDuration::from_micros(2)
            )
        )],
        "one hold of 2 µs between the set-ups and the master's reset"
    );
}

/// A close whose bus never goes idle still makes every write of its own
/// off the bus, as the vendor's close has no exit; the record keeps the
/// bus write that ran out at the close's site, and the close answers its
/// fault.
#[test]
fn a_close_whose_bus_is_stuck_makes_its_other_writes_and_keeps_the_fault() {
    let off_the_bus = |log: &JournalLog<Devices>| -> std::vec::Vec<Place> {
        places(log)
            .into_iter()
            .filter(|(region, _, direction)| {
                region.name() != "i2c_ana_mst"
                    && *direction == oer_portable_machine_model::Direction::Write
            })
            .collect()
    };
    let close = |devices: Devices| {
        let mut log = JournalLog::new(devices);
        let mut record = crate::record::PhyRecord::CLEAN;
        let closed = on(&mut log, |timer, hardware| {
            radio_lifecycle::execute_rf_close_with_hal::<_>(timer, hardware, &mut record)
        });
        (closed, record, off_the_bus(&log))
    };
    let (idle, clean, written) = close(ready_at_once());
    assert_eq!(idle, Ok(()));
    assert_eq!(clean, crate::record::PhyRecord::CLEAN);
    let stuck = with_frequency(
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::StuckFrom(0),
                SdmStable(AnalogAsWritten::behind_the_sensor_s_power_on()),
            ),
            AsWritten,
        ),
        FrequencyReadiness::After(0),
    );
    let (failed, record, written_stuck) = close(stuck);
    assert_eq!(failed, Err(super::PhyFault));
    assert_eq!(
        record.last().map(|last| last.site),
        Some(crate::record::WaitSite::CloseI2c)
    );
    assert_eq!(written_stuck, written, "every write off the bus is made");
}

/// A frequency never ready ends the wake with its fault, after the
/// three take-downs.
#[test]
fn a_frequency_never_ready_ends_the_wake_after_its_take_downs() {
    let mut log = JournalLog::new(frequency_ready(FrequencyReadiness::Never));
    let (woken, record) = wake_to_its_ends(&mut log);
    assert_eq!(woken, Err(super::PhyFault));
    assert_eq!(
        record.last(),
        Some(crate::record::ExhaustedWait {
            site: crate::record::WaitSite::WakeFrequencyReady,
            transaction: crate::record::Transaction::FrequencyReady,
        }),
        "the readiness that ran out is in the record, at the wake's site"
    );
}

/// The journal's timer read ten microseconds before the end of the
/// timer's range: a deadline of more is refused.
struct Late<'t, 'l, A: Answers>(&'t RunCounter<'l, A>);

impl<A: Answers> oer_portable_time_contracts_settle::SettleCounter for Late<'_, '_, A> {
    type Counter = oer_portable_machine_model::RunSteps;
    fn begin(
        &self,
        ask: oer_portable_time_contracts_settle::Ask,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.0.begin(ask)
    }
    fn cycles(
        &self,
        limit: oer_portable_time_contracts_settle::SettleLimit,
    ) -> oer_portable_values_counter::Ticks<Self::Counter> {
        self.0.cycles(limit)
    }

    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        self.0.sample()
    }
}

impl<A: Answers> oer_portable_time_contracts_clock::Clock for Late<'_, '_, A> {
    fn now(&self) -> oer_portable_time_values::Instant {
        oer_portable_time_values::Instant::from_micros(u64::MAX - 10)
    }
}

impl<A: Answers> oer_portable_time_contracts_clock::Timer for Late<'_, '_, A> {
    fn wait_until(&self, _at: oer_portable_time_values::Instant) -> impl Future<Output = ()> {
        core::future::ready(())
    }
}

impl<A: Answers> crate::wait::WaitTally for Late<'_, '_, A> {
    const COUNTS: bool = false;
    fn waited(
        &self,
        _kind: crate::wait::Waited,
        _asked: oer_portable_time_values::Duration,
        _taken: oer_portable_time_values::Duration,
    ) {
    }
    fn polled(
        &self,
        _kind: crate::wait::Polled,
        _reads: u32,
        _ready: crate::wait::Seen,
        _taken: crate::wait::PollSpan,
    ) {
    }
}

/// A readiness deadline past the timer's range ends the wake after its
/// take-downs, and the record keeps the refusal at the wake's site.
#[test]
fn a_refused_readiness_deadline_ends_the_wake_and_is_in_the_record() {
    let mut log = JournalLog::new(frequency_ready(FrequencyReadiness::Never));
    let mut state = PhyState::new(PhyConfig::production());
    let woken = on(&mut log, |timer, hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal(
            &Late(timer),
            hardware,
            &mut state,
            crate::channel::REGISTRATION_CHANNEL,
        ))
    });
    assert_eq!(woken, Err(super::PhyFault));
    assert!(places(&log).ends_with(&wake_take_downs()));
    assert_eq!(
        state.record().last(),
        Some(crate::record::ExhaustedWait {
            site: crate::record::WaitSite::WakeFrequencyReady,
            transaction: crate::record::Transaction::DeadlineRefused,
        })
    );
    assert_eq!(state.record().count(), 1, "nothing ran out before it");
}

/// The wake with the bus's hosts busy from each of its commands: every
/// run ends with its fault and its record keeps where, in the
/// wake's order, after the wake's three take-downs; the second I2C stage's
/// and the TX capacitance's runs keep the byte they stopped at. Past its
/// last command the wake ends and the record is clean.
#[test]
fn every_bus_wait_of_the_wake_that_runs_out_is_kept_in_the_record() {
    use crate::record::WaitSite as Site;
    let mut sites = std::vec::Vec::new();
    let mut woke = false;
    for from in 0..400 {
        let mut log = JournalLog::new(with_frequency(
            PhyDevices::with_analog(
                PbusScript::Idle(HostIdle::AtFirstRead),
                WifiBaseband::Enabled,
                AnalogMaster::new(
                    HostScript::StuckFrom(from),
                    SdmStable(AnalogAsWritten::behind_the_sensor_s_power_on()),
                ),
                AsWritten,
            ),
            FrequencyReadiness::After(0),
        ));
        let (woken, record) = wake_to_its_ends(&mut log);
        if woken == Ok(()) {
            // Past the wake's last command: nothing ran out.
            assert_eq!(record, crate::record::PhyRecord::CLEAN, "{from}");
            woke = true;
            break;
        }
        assert_eq!(woken, Err(super::PhyFault), "{from}");
        let last = record.last().expect("the record keeps where");
        sites.push(last.site);
        if matches!(last.site, Site::WakeI2cStageTwo | Site::WakeTxCap) {
            assert!(
                matches!(last.transaction, crate::record::Transaction::AnalogBus(_)),
                "{from}: {last:?}"
            );
        }
    }
    assert!(woke, "the wake ends within its commands");
    sites.dedup();
    assert_eq!(
        sites,
        [
            Site::WakeI2cConfiguration,
            Site::WakeOpenI2c,
            Site::WakeI2cConfiguration,
            Site::WakeI2cStageTwo,
            Site::WakeFrequencyI2c,
            Site::WakeTxCap,
            Site::WakeClockGenerator,
        ]
    );
}

/// The analog bus's whole transactions over the PHY's master, each wait
/// the PHY's observation settle.
mod analog_bus {

    use oer_portable_bus_byte_registers::{ByteField, FieldValue};
    use oer_portable_machine_model::{Answers, AsWritten, JournalLog};
    use oer_portable_time_contracts_settle::Unsettled;
    use oer_soc_espressif_esp32s31_hal::radio::phy::i2c::Field;
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
    use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as bus;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Fault;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::Request;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_byte;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
    use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
    use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
    use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

    use super::{Address, RunCounter, analog_i2c};
    use crate::wait::poll::observation_settle;

    /// The byte an analog read is answered with.
    const ANSWERED: u8 = 0b1010_0101;

    /// The observation settle's attempts: twenty samples of the stepping
    /// counter, a microsecond each.
    const SETTLE_ATTEMPTS: u32 = 20;

    /// The analog registers, each read answered [`ANSWERED`].
    struct Answered;

    impl AnalogSpace for Answered {
        fn written(&self, _: Address, _: u8, _: oer_portable_machine_model::RunInstant) {}

        fn answer(&self, _: Address, _: oer_portable_machine_model::RunInstant) -> u8 {
            ANSWERED
        }
    }

    /// The models of a run: the hosts idle as the script says over
    /// [`Answered`], PBUS idle, the baseband enabled, every other word as
    /// written.
    type Devices = PhyDevices<AsWritten, Answered>;

    fn answers(idle: HostIdle) -> Devices {
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(HostScript::Idle(idle), Answered),
            AsWritten,
        )
    }

    /// Where a run left the master: the commands it published, and whether
    /// the last read of a host's control word found it busy.
    #[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
    struct End {
        commands: usize,
        busy_at_last_read: Option<bool>,
    }

    impl End {
        fn of(master: &AnalogMaster<Answered>) -> Self {
            Self {
                commands: master.commands(),
                busy_at_last_read: master.busy_at_last_read(),
            }
        }
    }

    /// A run's end after `commands`, its host idle at its last read.
    const fn idle_end(commands: usize) -> End {
        End {
            commands,
            busy_at_last_read: Some(false),
        }
    }

    /// A run's end after `commands`, its host busy at its last read.
    const fn busy_end(commands: usize) -> End {
        End {
            commands,
            busy_at_last_read: Some(true),
        }
    }

    #[test]
    fn the_answers_reach_both_paths() {
        // A read on the bus is answered the analog byte.
        assert_eq!(
            on_the_bus(
                &mut JournalLog::new(answers(HostIdle::AtFirstRead)),
                Case::ReadByte
            ),
            Ok(Some(ANSWERED))
        );
    }

    use analog_i2c::ulp_bod::i2c_bod_threshold::I2cBodThreshold;
    const FIELD: Field<I2cBodThreshold> = analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD;
    const ROUTED_FIELD: ByteField<Request, I2cBodThreshold> = match routed_field(FIELD) {
        Some(field) => field,
        None => panic!("a host serves the field's block"),
    };
    const BYTE: Request = match routed(analog_i2c::bbtop::rf_close_control::ADDRESS) {
        Some(byte) => byte,
        None => panic!("a host serves the byte's block"),
    };
    const ROUTED_PLACED: FieldValue<Request> = ROUTED_FIELD.place(I2cBodThreshold::Mv2400.code());

    /// A transaction on the bus.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Case {
        ReadByte,
    }

    impl Case {
        const ALL: [Self; 1] = [Self::ReadByte];

        /// Where the transaction may end over these answers: done, or its
        /// fault in its first command (the read publishes at once: no end
        /// before its command). They keep a host
        /// busy alike after each command, so a field write's read runs out
        /// first: the write's own fault is the bus's tests' (`PerCommand`).
        fn ends(self) -> &'static [(bool, End)] {
            const ONE: [(bool, End); 2] = [(true, idle_end(1)), (false, busy_end(1))];
            match self {
                Self::ReadByte => &ONE,
            }
        }

        /// The bus's transaction over `master` in `settle`: the byte or field
        /// read, none for a write.
        fn on_the_bus<P: oer_portable_machine_mmio::Placement, A: Answers>(
            self,
            master: bus::Master<'_, P>,
            settle: oer_portable_time_contracts_settle::Settle<'_, RunCounter<'_, A>>,
        ) -> Result<Option<u8>, Fault<Unsettled>> {
            match self {
                Self::ReadByte => read_byte(master, BYTE, settle).map(Some),
            }
        }
    }

    /// The bus's transaction of `case` over the PHY's master, in the PHY's
    /// observation settle.
    fn on_the_bus<A: Answers>(
        log: &mut JournalLog<A>,
        case: Case,
    ) -> Result<Option<u8>, Fault<Unsettled>> {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let timer = RunCounter::new(log);
        with_sensed_hardware(log, memories, |hardware| {
            case.on_the_bus(analog_master(hardware), observation_settle(&timer))
        })
        .expect("each memory holds its block's window")
    }

    #[test]
    fn each_transaction_ends_done_or_in_its_fault_as_the_host_answers() {
        for case in Case::ALL {
            let mut ends = std::collections::BTreeSet::new();
            for idle in HostIdle::every_for(oer_portable_time_values::Duration::from_micros(
                u64::from(SETTLE_ATTEMPTS),
            )) {
                let mut log = JournalLog::new(answers(idle));
                let outcome = on_the_bus(&mut log, case);
                let left = End::of(&log.answers().analog);
                match outcome {
                    Ok(read) => assert_eq!(read, Some(ANSWERED), "{case:?} {idle:?}"),
                    Err(fault) => {
                        assert_eq!(fault.address, BYTE.address(), "{case:?} {idle:?}");
                        assert_eq!(fault.exhausted, Unsettled);
                    }
                }
                // A host idle at once ends the read done.
                if matches!(idle, HostIdle::AtFirstRead) {
                    assert_eq!((outcome.is_ok(), left), (true, idle_end(1)), "{case:?}");
                }
                ends.insert((outcome.is_ok(), left));
            }
            for place in case.ends() {
                assert!(
                    ends.contains(place),
                    "{case:?}: {place:?} not reached: {ends:?}"
                );
            }
        }
    }

    /// The PHY's field write over a host busy for 17 µs after each command
    /// (fifteen observations) ends done, each wait an observation settle of
    /// its own; one busy for 22 µs outlasts its settle and ends in the
    /// bus's fault, written to the record.
    #[test]
    fn the_phy_s_field_write_gives_each_wait_its_observation_settle() {
        use crate::record::{ExhaustedWait, PhyRecord, Transaction, WaitSite};
        for idle in [17, 22].map(|micros| {
            HostIdle::AfterEachCommand(oer_portable_time_values::Duration::from_micros(micros))
        }) {
            let mut log = JournalLog::new(answers(idle));
            let memories = RadioMemories::new(&mut log, 0);
            let timer = RunCounter::new(&log);
            let mut record = PhyRecord::CLEAN;
            let written = with_sensed_hardware(&log, memories, |hardware| {
                crate::analog::i2c::write_field(
                    &timer,
                    hardware,
                    ROUTED_PLACED,
                    &mut record,
                    WaitSite::TrackingField,
                )
            })
            .expect("each memory holds its block's window");
            if idle
                == HostIdle::AfterEachCommand(oer_portable_time_values::Duration::from_micros(17))
            {
                assert_eq!(written, Ok(()));
                assert_eq!(record, PhyRecord::CLEAN);
            } else {
                assert_eq!(written, Err(crate::fault::PhyFault));
                assert_eq!(
                    record.last(),
                    Some(ExhaustedWait {
                        site: WaitSite::TrackingField,
                        transaction: Transaction::AnalogBus(ROUTED_PLACED.address().address()),
                    })
                );
            }
        }
    }
}

mod baseband;
mod channel;
mod iq;
mod owner;
mod receive;
mod registration;
mod rf_init;
mod search;
mod state;
mod take_down;
mod tracking;
mod transmit;
