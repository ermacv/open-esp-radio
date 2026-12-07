//! Today's close and wake, run on the journal of register accesses over
//! the devices' models.

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_chips_esp32s31_hal::radio::phy::{
    devices::{
        AnalogAsWritten, AnalogMaster, AnalogSpace, FrequencyReadiness, FrequencySynthesizer,
        HostScript, PbusScript, PhyDevices, WifiBaseband,
    },
    i2c::{Address, analog_i2c},
    registers::journal::{HostIdle, RadioMemories, with_hardware},
};
use oer_portable_time::Instant;
use oer_tools_test_journal::{Answers, AsWritten, JournalLog, compare_runs};

use super::radio_lifecycle;
use oer_portable_time_virtual::VirtualCounter;

use crate::journal_runs::{self as runs, Mark, Marking};
use crate::{PhyConfig, PhyState, RomShortDelay};

/// The transmit tests' timer (they move onto [`Marking`] with
/// their own migration): a timer over a run's time: each sample of its settle counter moves it
/// a microsecond, and its waits end at once at their deadline, the time
/// moved to it.
struct Stepping<'t>(&'t VirtualCounter);

impl oer_portable_clock::Clock for Stepping<'_> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::from(self.0.now()))
    }
}

impl oer_portable_clock::Timer for Stepping<'_> {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        let ahead = at.as_micros().saturating_sub(u64::from(self.0.now()));
        self.0
            .advance(u32::try_from(ahead).expect("a test's wait fits the run's time"));
        core::future::ready(())
    }
}

impl oer_portable_settle::SettleCounter for Stepping<'_> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        self.0.sample()
    }
}

impl oer_portable_cooperate::CooperativeTimer for Stepping<'_> {
    fn should_yield(&self) -> bool {
        false
    }
}

impl crate::executor::wait::WaitTally for Stepping<'_> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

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
    closed: Result<(), super::PhyTargetPortError>,
    woken: Result<(), super::PhyTargetPortError>,
}

/// Run today's close (the temperature observation, `phy_close_rf`, the
/// sensor's release) and wake (`phy_wakeup_init`) in the order the owner's
/// guards run them, over the chip's blocks added to `log`.
fn close_and_wake<A: Answers>(log: &mut JournalLog<A, Mark>) -> Outcomes {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = Marking::new(log);
    let mut state = PhyState::new(PhyConfig::production());
    with_hardware(log, memories, |hardware| {
        let closed = radio_lifecycle::observe_temperature_with_hal(&timer, hardware, &mut state)
            .map_err(|failure| match failure {
                super::PhyRfCloseTemperatureFailure::Recoverable(error)
                | super::PhyRfCloseTemperatureFailure::HardwareAmbiguous(error) => error,
            })
            .and_then(|()| {
                radio_lifecycle::execute_rf_close_with_hal::<RomShortDelay, _>(&timer, hardware)
            })
            .map(|()| oer_chips_esp32s31_hal::radio::phy::temperature::release(hardware));
        let woken = run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &mut state,
        ));
        Outcomes { closed, woken }
    })
    .expect("each memory holds its block's window")
}

/// Today's wake alone, over the chip's blocks added to `log`.
fn wake<A: Answers>(log: &mut JournalLog<A, Mark>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = Marking::new(log);
    let mut state = PhyState::new(PhyConfig::production());
    let woken = with_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &mut state,
        ))
    })
    .expect("each memory holds its block's window");
    assert_eq!(woken, Ok(()));
}

/// The analog registers as written, but the SDM's sample, which reads
/// stable at once.
struct SdmStable(AnalogAsWritten);

impl AnalogSpace for SdmStable {
    fn written(&self, address: Address, byte: u8, now: u32) {
        self.0.written(address, byte, now);
    }

    fn answer(&self, address: Address, now: u32) -> u8 {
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
/// once. The MAC's local time reads as written: its one read on these
/// paths, at the software frequency boundary, keeps no value.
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
                SdmStable(AnalogAsWritten::new(0)),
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
    let mut log = JournalLog::marked(ready_at_once());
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
    let mut log = JournalLog::marked(ready_at_once());
    close_and_wake(&mut log);
    let close_first = log.entries();
    let mut log = JournalLog::marked(ready_at_once());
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
    assert_eq!(difference.index, 0);
    assert_eq!(difference.first, close_first.first().copied());
    assert_eq!(difference.second, wake_first.first().copied());
}

/// Run `body` over the chip's blocks added to `log`, with a stepping timer.
fn on<A: Answers, R>(
    log: &mut JournalLog<A, Mark>,
    body: impl FnOnce(
        &Marking<'_, A>,
        &mut oer_chips_esp32s31_hal::radio::domain::PhyHardware<
            '_,
            oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<'_, A, Mark>,
        >,
    ) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = Marking::new(log);
    with_hardware(log, memories, |hardware| body(&timer, hardware))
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
            let mut record = crate::record::PhyRecord::Clean;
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

/// The close's edges in the vendor's order, each an operation of the HAL
/// or the PHY's direct analog write with its literal address and value.
///
/// SOURCE: the vendor's `phy_close_rf` as `lifecycle`'s close graph
/// recovered it (no evidence record names the function yet); the
/// immediate clock power's write of zero writes nothing
/// (BLOB_LIBPHY_PHY_XPD_RF_NEW_20260907, S31_PMU_HEADERS).
fn vendor_close<A: Answers>(log: &mut JournalLog<A, Mark>) {
    use oer_chips_esp32s31_hal::{
        radio::phy::{agc, analog_i2c as rf, clock, frequency, i2c},
        types::{PhyBbpllCalibration, PhyFrequencyControl},
    };
    let written = on(log, |timer, hardware| {
        frequency::set_hardware_control(hardware, PhyFrequencyControl::Software);
        agc::disable(hardware);
        clock::clear_rf_baseband_control(hardware);
        <RomShortDelay as crate::executor::wait::PhyShortDelay>::settle(
            timer,
            crate::executor::wait::SETTLE_ONE_MICRO,
        );
        crate::target_executor::write_i2c_direct(
            timer,
            hardware,
            analog_i2c::bbtop::rf_close_control::ADDRESS,
            0x07,
        )?;
        rf::power_off_rf_circuits(hardware);
        clock::close_frontend_baseband(hardware);
        i2c::configure_bbpll_calibration(hardware, PhyBbpllCalibration::Enabled);
        crate::target_executor::write_i2c_direct(
            timer,
            hardware,
            analog_i2c::bias::i2c_bias_dreg_1p6::ADDRESS,
            0x77,
        )?;
        crate::target_executor::write_i2c_direct(
            timer,
            hardware,
            analog_i2c::bias::i2c_bias_dreg_1p1_pvt::ADDRESS,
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
            let closed = on(log, |timer, hardware| {
                radio_lifecycle::execute_rf_close_with_hal::<RomShortDelay, _>(timer, hardware)
            });
            assert_eq!(closed, Ok(()));
        },
        vendor_close,
    );
    assert_eq!(difference, None);
}

/// The wake's reset of the analog master over hosts idle as `idle` says:
/// its result and the commands (the control-word writes, here the reset's
/// pulses) the master saw.
fn master_reset(idle: HostIdle) -> (Result<(), super::PhyTargetPortError>, usize) {
    let mut log = JournalLog::marked(PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(HostScript::Idle(idle), AnalogAsWritten::new(0)),
        AsWritten,
    ));
    let reset = on(&mut log, |timer, hardware| {
        radio_lifecycle::reset_wake_i2c_master(timer, hardware)
    });
    (reset, log.answers().analog.commands())
}

/// An idle host is left as it is: no reset pulse.
#[test]
fn the_wake_s_master_reset_pulses_no_idle_host() {
    assert_eq!(master_reset(HostIdle::AtFirstRead), (Ok(()), 0));
}

/// Hosts busy for the run's first microsecond: the first is pulsed and
/// waited for, the second, read after it, is idle and left.
#[test]
fn the_wake_s_master_reset_pulses_a_busy_host_and_waits_for_it() {
    assert_eq!(
        master_reset(HostIdle::After(oer_portable_time::Duration::from_micros(1))),
        (Ok(()), 1)
    );
}

/// A host busy after its pulse ends the reset at that host, the edge timed
/// out, the second host not pulsed.
#[test]
fn a_host_busy_after_its_reset_pulse_ends_the_reset_at_that_host() {
    assert_eq!(
        master_reset(HostIdle::Never),
        (Err(super::PhyTargetPortError::HardwareEdgeTimedOut), 1)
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
    use oer_chips_esp32s31_hal::radio::phy::i2c::{
        Host, pulse_master_reset, sample_master_reset_busy,
    };
    let devices = || {
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::After(oer_portable_time::Duration::from_micros(3))),
                AnalogAsWritten::new(0),
            ),
            AsWritten,
        )
    };
    let difference = compare_runs(
        devices,
        |log| {
            assert_eq!(
                on(log, |timer, hardware| {
                    radio_lifecycle::reset_wake_i2c_master(timer, hardware)
                }),
                Ok(())
            );
        },
        |log| {
            on(log, |counter, hardware| {
                let _busy = sample_master_reset_busy(hardware, Host::Host0);
                pulse_master_reset(hardware, Host::Host0);
                // The vendor polls host 0 until idle, with no bound
                // (+0x66…+0x6e); the bound is ours: 20 µs, the worst direct
                // wait the W2 measurements on s31-a saw (18.6 µs), as
                // `executor::wait::poll::OBSERVATION_MICROS` names it.
                let idle = oer_portable_settle::settle(runs::poll(counter, 20), || {
                    (!sample_master_reset_busy(hardware, Host::Host0)).then_some(())
                });
                assert_eq!(idle, Ok(()));
                let _busy = sample_master_reset_busy(hardware, Host::Host1);
            });
        },
    );
    assert_eq!(difference, None);
}

/// The wake ends with the synthesizer at the state's channel: its control
/// word's channel index is the channel's.
#[test]
fn the_wake_restores_the_state_s_channel() {
    let mut log = JournalLog::marked(ready_at_once());
    wake(&mut log);
    let channel = PhyState::new(PhyConfig::production()).current_wifi_channel();
    assert_eq!(
        log.answers().fe.frequency.channel_index(),
        Some(crate::analog::frequency::phy_frequency_channel_index(
            channel
        ))
    );
}

/// Today's wake alone over `devices`, its result.
fn woken(devices: Devices) -> Result<(), super::PhyTargetPortError> {
    let mut log = JournalLog::marked(devices);
    let mut state = PhyState::new(PhyConfig::production());
    on(&mut log, |timer, hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            timer, hardware, &mut state,
        ))
    })
}

/// The wake's wait for the frequency reads it again after its cadence
/// while its 20 µs last: ready at the second read, the wake ends done;
/// never ready, at the edge's timeout.
#[test]
fn the_wake_s_frequency_wait_reads_again_within_its_deadline() {
    assert_eq!(woken(frequency_ready(FrequencyReadiness::After(1))), Ok(()));
    assert_eq!(
        woken(frequency_ready(FrequencyReadiness::Never)),
        Err(super::PhyTargetPortError::HardwareEdgeTimedOut)
    );
}

/// A timer at the end of its range: every deadline after it overflows.
struct AtEnd<'t, A: Answers>(Marking<'t, A>);

impl<A: Answers> oer_portable_clock::Clock for AtEnd<'_, A> {
    fn now(&self) -> Instant {
        Instant::from_micros(u64::MAX)
    }
}

impl<A: Answers> oer_portable_clock::Timer for AtEnd<'_, A> {
    fn wait_until(&self, _: Instant) -> impl Future<Output = ()> {
        core::future::ready(())
    }
}

impl<A: Answers> oer_portable_settle::SettleCounter for AtEnd<'_, A> {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        self.0.cycles(limit)
    }
    fn sample(&self) -> u32 {
        self.0.sample()
    }
}

impl<A: Answers> oer_portable_cooperate::CooperativeTimer for AtEnd<'_, A> {
    fn should_yield(&self) -> bool {
        false
    }
}

impl<A: Answers> crate::executor::wait::WaitTally for AtEnd<'_, A> {
    const COUNTS: bool = false;
    fn waited(&self, _kind: crate::executor::wait::Waited, _asked: u64, _taken: u64) {}
    fn polled(&self, _kind: crate::executor::wait::Polled, _reads: u32, _ready: bool, _taken: u64) {
    }
}

/// The wake's second I2C stage over hosts busy for 2 µs after each
/// command waits between its observations; a timer whose deadline
/// overflows refuses that wait, and the wake ends at the refusal, not at
/// an edge's timeout. The bus's transactions before it wait on the settle
/// counter and pass.
#[test]
fn the_wake_ends_at_its_second_i2c_stage_s_refused_wait() {
    let mut log = JournalLog::marked(with_frequency(
        PhyDevices::with_analog(
            PbusScript::Idle(HostIdle::AtFirstRead),
            WifiBaseband::Enabled,
            AnalogMaster::new(
                HostScript::Idle(HostIdle::AfterEachCommand(
                    oer_portable_time::Duration::from_micros(2),
                )),
                SdmStable(AnalogAsWritten::new(0)),
            ),
            AsWritten,
        ),
        FrequencyReadiness::After(0),
    ));
    let mut state = PhyState::new(PhyConfig::production());
    let memories = RadioMemories::new(&mut log, 0);
    let log = &log;
    let timer = AtEnd(Marking::new(log));
    let woken = with_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &mut state,
        ))
    })
    .expect("each memory holds its block's window");
    assert_eq!(woken, Err(super::PhyTargetPortError::DeadlineOverflow));
}

/// The front end's register update, lowered from the RF-init prefix to its
/// MMIO binding, writes what the update writes and completes as the
/// update.
#[test]
fn the_front_end_update_s_binding_writes_the_update() {
    use crate::{
        analog::i2c::{PhyRfInitPrefixAction, PhyRfInitPrefixCompletion},
        calibration::cold::PhyColdMmioBinding,
    };
    let bound = |action: PhyRfInitPrefixAction| {
        move |log: &mut JournalLog<_>| {
            let memories = RadioMemories::new(log, 0);
            let completion = with_hardware(log, memories, |hardware| {
                PhyColdMmioBinding::new(action)
                    .expect("an MMIO action")
                    .execute_target(hardware, || {})
            })
            .expect("each memory holds its block's window");
            assert_eq!(
                completion,
                Ok(PhyRfInitPrefixCompletion::FrontEndRegisterUpdateConfigured)
            );
        }
    };
    let direct = |log: &mut JournalLog<_>| {
        let memories = RadioMemories::new(log, 0);
        with_hardware(log, memories, |hardware| {
            crate::hardware::configure_phy_front_end_update(hardware);
        })
        .expect("each memory holds its block's window");
    };
    assert_eq!(
        compare_runs(
            ready_at_once,
            bound(PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate),
            direct
        ),
        None
    );
    let mut log = JournalLog::marked(ready_at_once());
    direct(&mut log);
    assert!(!log.accesses().is_empty());
}

/// The analog bus's whole transactions against the tracking engine's
/// direct completion of the cold transaction as it stood (`complete`
/// below), of the same request, over the same answers.
mod analog_bus {
    use core::cell::Cell;

    use oer_chips_esp32s31_hal::{
        peripherals::analog_bus::{
            self as bus, Fault, Request, read_byte, read_field, routed, routed_field, write_byte,
            write_field,
        },
        radio::phy::{
            devices::{
                AnalogMaster, AnalogSpace, HostScript, PbusScript, PhyDevices, WifiBaseband,
            },
            i2c::{Field, Placed},
            registers::{
                analog_master,
                journal::{HostIdle, RadioMemories, with_hardware},
            },
        },
    };
    use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};
    use oer_portable_settle::Unsettled;
    use oer_tools_test_journal::{Answers, AsWritten, JournalLog};

    use super::{Address, Mark, Marking, analog_i2c};
    use crate::{
        calibration::cold::{
            PhyColdI2cAction, PhyColdI2cError, PhyColdI2cOutcome, PhyColdI2cRequest,
            PhyColdI2cTransaction,
        },
        executor::wait::poll::observation_settle,
    };

    /// The byte an analog read is answered with.
    const ANSWERED: u8 = 0b1010_0101;

    /// The observation settle's attempts: twenty samples of the stepping
    /// counter, a microsecond each.
    const SETTLE_ATTEMPTS: u32 = 20;

    /// The analog registers, each read answered [`ANSWERED`].
    struct Answered;

    impl AnalogSpace for Answered {
        fn written(&self, _: Address, _: u8, _: u32) {}

        fn answer(&self, _: Address, _: u32) -> u8 {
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

    const fn end(commands: usize, busy: bool) -> End {
        End {
            commands,
            busy_at_last_read: Some(busy),
        }
    }

    #[test]
    fn the_answers_reach_both_paths() {
        // A read today and on the bus is answered the analog byte.
        assert_eq!(
            on_the_bus(
                &mut JournalLog::marked(answers(HostIdle::AtFirstRead)),
                Case::ReadByte
            ),
            Ok(Some(ANSWERED))
        );
    }

    const FIELD: Field = analog_i2c::ulp_bod::i2c_bod_threshold::I2C_BOD_THRESHOLD;
    const ROUTED_FIELD: AnalogField<Request> = match routed_field(FIELD) {
        Some(field) => field,
        None => panic!("a host serves the field's block"),
    };
    const BYTE: Request = match routed(analog_i2c::bbtop::rf_close_control::ADDRESS) {
        Some(byte) => byte,
        None => panic!("a host serves the byte's block"),
    };
    const PLACED: Placed = match FIELD.place(7) {
        Some(value) => value,
        None => panic!("the value fits the field"),
    };
    const ROUTED_PLACED: FieldValue<Request> = match ROUTED_FIELD.place(7) {
        Some(value) => value,
        None => panic!("the value fits the field"),
    };

    /// The tracking engine's direct completion of a cold transaction, as it
    /// stood before the channel's program: every step inside one
    /// observation settle, a published command sampled once in the same
    /// attempt. The reference the bus's transactions are compared with.
    fn complete<S, E, C: oer_portable_clock::Clock + oer_portable_settle::SettleCounter>(
        clock: &C,
        state: &mut S,
        action: impl Fn(&S) -> PhyColdI2cAction,
        mut advance: impl FnMut(&mut S, PhyColdI2cAction) -> Result<(), E>,
    ) -> Result<bool, E> {
        crate::executor::wait::poll::bounded(clock, || {
            let next = action(state);
            if matches!(next, PhyColdI2cAction::Complete(_)) {
                return Ok(true);
            }
            advance(state, next)?;
            let after = action(state);
            if matches!(
                (next, after),
                (
                    PhyColdI2cAction::StartRead { .. },
                    PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                ) | (
                    PhyColdI2cAction::StartWrite { .. },
                    PhyColdI2cAction::AwaitWriteCompletionEdge { .. }
                )
            ) {
                advance(state, after)?;
            }
            Ok(matches!(action(state), PhyColdI2cAction::Complete(_)))
        })
    }

    /// Today's direct completion of `request` in one observation settle:
    /// its outcome, none when the settle passed.
    fn today<A: Answers>(
        log: &mut JournalLog<A, Mark>,
        request: PhyColdI2cRequest,
    ) -> Option<PhyColdI2cOutcome> {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let timer = Marking::new(log);
        with_hardware(log, memories, |hardware| {
            let mut transaction = PhyColdI2cTransaction::new(request);
            let completed = complete(
                &timer,
                &mut transaction,
                PhyColdI2cTransaction::action,
                |transaction, action| {
                    match action {
                        PhyColdI2cAction::StartRead { .. }
                        | PhyColdI2cAction::StartWrite { .. } => {
                            match transaction.start_target(hardware) {
                                Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                                Err(error) => return Err(error),
                            }
                        }
                        PhyColdI2cAction::AwaitReadCompletionEdge { .. }
                        | PhyColdI2cAction::AwaitWriteCompletionEdge { .. } => {
                            transaction.observe_target_edge(hardware)?;
                        }
                        PhyColdI2cAction::Complete(_) => {}
                    }
                    Ok(())
                },
            )
            .expect("today's transaction takes its edges in order");
            match (completed, transaction.action()) {
                (true, PhyColdI2cAction::Complete(outcome)) => Some(outcome),
                (true, action) => panic!("a completed transaction ends complete: {action:?}"),
                (false, _) => None,
            }
        })
        .expect("each memory holds its block's window")
    }

    /// A request, today and on the bus.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Case {
        ReadByte,
        WriteByte,
        ReadField,
        WriteField,
    }

    impl Case {
        const ALL: [Self; 4] = [
            Self::ReadByte,
            Self::WriteByte,
            Self::ReadField,
            Self::WriteField,
        ];

        /// Where the transaction may end over these answers: done, or its
        /// fault with no command and in its first command. They keep a host
        /// busy alike after each command, so a field write's read runs out
        /// first: the write's own fault is the bus's tests' (`PerCommand`).
        fn ends(self) -> &'static [(bool, End)] {
            const ONE: [(bool, End); 3] = [
                (true, end(1, false)),
                (false, end(0, true)),
                (false, end(1, true)),
            ];
            const TWO: [(bool, End); 3] = [
                (true, end(2, false)),
                (false, end(0, true)),
                (false, end(1, true)),
            ];
            match self {
                Self::ReadByte | Self::WriteByte | Self::ReadField => &ONE,
                Self::WriteField => &TWO,
            }
        }

        /// Today's request.
        const fn request(self) -> PhyColdI2cRequest {
            match self {
                Self::ReadByte => PhyColdI2cRequest::read_byte(BYTE.address()),
                Self::WriteByte => PhyColdI2cRequest::write_byte(BYTE.address(), ANSWERED),
                Self::ReadField => PhyColdI2cRequest::read_field(FIELD),
                Self::WriteField => PhyColdI2cRequest::write_field(PLACED),
            }
        }

        /// The bus's transaction over `master` in `settle`: the byte or field
        /// read, none for a write.
        fn on_the_bus<P: oer_portable_mmio::Placement, A: Answers>(
            self,
            master: bus::Master<'_, P>,
            settle: oer_portable_settle::Settle<'_, Marking<'_, A>>,
        ) -> Result<Option<u8>, Fault<Unsettled>> {
            match self {
                Self::ReadByte => read_byte(master, BYTE, settle).map(Some),
                Self::WriteByte => write_byte(master, BYTE, ANSWERED, settle).map(|()| None),
                Self::ReadField => read_field(master, ROUTED_FIELD, settle).map(Some),
                Self::WriteField => write_field(master, ROUTED_PLACED, settle).map(|()| None),
            }
        }
    }

    /// The bus's transaction of `case` over the PHY's master, in the PHY's
    /// observation settle.
    fn on_the_bus<A: Answers>(
        log: &mut JournalLog<A, Mark>,
        case: Case,
    ) -> Result<Option<u8>, Fault<Unsettled>> {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let timer = Marking::new(log);
        with_hardware(log, memories, |hardware| {
            case.on_the_bus(analog_master(hardware), observation_settle(&timer))
        })
        .expect("each memory holds its block's window")
    }

    #[test]
    fn each_transaction_makes_today_s_accesses_and_ends_as_today() {
        let mut apart = std::vec::Vec::new();
        for case in Case::ALL {
            let mut ends = std::collections::BTreeSet::new();
            for idle in HostIdle::every_for(oer_portable_time::Duration::from_micros(u64::from(
                SETTLE_ATTEMPTS,
            ))) {
                let old = Cell::new(None);
                let new = Cell::new(None);
                // The two take their settles at other places: their
                // accesses are compared, not their marks.
                let difference =
                    oer_tools_test_journal::compare_runs_by(
                        || answers(idle),
                        |entries| {
                            entries
                                .iter()
                                .enumerate()
                                .filter_map(|(index, entry)| match entry {
                                    oer_tools_test_journal::Entry::Access(access) => Some((
                                        index,
                                        oer_tools_test_journal::Entry::<
                                            oer_tools_test_journal::Unmarked,
                                        >::Access(*access),
                                    )),
                                    oer_tools_test_journal::Entry::Mark(_) => None,
                                })
                                .collect()
                        },
                        |log| old.set(Some(today(log, case.request()))),
                        |log| {
                            let outcome = on_the_bus(log, case);
                            new.set(Some((outcome, End::of(&log.answers().analog))));
                        },
                    );
                let (old, (new, end)) = (old.get().expect("ran"), new.get().expect("ran"));
                // The two observe the host at other instants of the run's
                // time: today's at its command's own instant and then once
                // a microsecond, in one window for every command; the
                // bus's from 2 µs after each command, in a settle of its
                // own. Their accesses part only over a host busy for a
                // time after its command; there their outcomes are
                // compared.
                assert!(
                    difference.is_none() || matches!(idle, HostIdle::AfterEachCommand(_)),
                    "{case:?} {idle:?}: {difference:?}"
                );
                if old.is_some() != new.is_ok() {
                    apart.push((case, idle, old.is_some(), new.is_ok(), end));
                    continue;
                }
                match (old, new) {
                    (Some(PhyColdI2cOutcome::Read { value, .. }), Ok(Some(read))) => {
                        assert_eq!(value, read, "{case:?} {idle:?}");
                    }
                    (Some(PhyColdI2cOutcome::Written { .. }), Ok(None)) => {}
                    (None, Err(fault)) => {
                        assert_eq!(fault.address, case.request().address());
                        assert_eq!(fault.exhausted, Unsettled);
                    }
                    (old, new) => panic!("{case:?} {idle:?}: today {old:?}, on the bus {new:?}"),
                }
                ends.insert((new.is_ok(), end));
            }
            for place in case.ends() {
                assert!(
                    ends.contains(place),
                    "{case:?}: {place:?} not reached: {ends:?}"
                );
            }
        }
        // Where the bus ends otherwise than `0b100518b`. Today's one window,
        // as `0b100518b`'s, spans 20 µs from the first command: a host busy
        // for 20 or 21 µs after its one command, or for 10 to 21 µs after
        // each of a field write's two, outlasts it and ends in a fault. The
        // bus observes each command from 2 µs to 21 µs after it, so the
        // transaction ends done.
        let busy =
            |micros| HostIdle::AfterEachCommand(oer_portable_time::Duration::from_micros(micros));
        let single =
            |case| (20..=21).map(move |micros| (case, busy(micros), false, true, end(1, false)));
        assert_eq!(
            apart,
            single(Case::ReadByte)
                .chain(single(Case::WriteByte))
                .chain(single(Case::ReadField))
                .chain((10..=21).map(|micros| (
                    Case::WriteField,
                    busy(micros),
                    false,
                    true,
                    end(2, false)
                )))
                .collect::<std::vec::Vec<_>>()
        );
    }

    /// The PHY's field write over a host busy for 17 µs after each command
    /// (fifteen observations) ends done, each wait an observation settle of
    /// its own; one busy for 22 µs outlasts its settle and ends in the
    /// bus's fault, written to the record.
    #[test]
    fn the_phy_s_field_write_gives_each_wait_its_observation_settle() {
        use crate::record::{ExhaustedWait, PhyRecord, Transaction, WaitSite};
        for idle in [17, 22].map(|micros| {
            HostIdle::AfterEachCommand(oer_portable_time::Duration::from_micros(micros))
        }) {
            let mut log = JournalLog::marked(answers(idle));
            let memories = RadioMemories::new(&mut log, 0);
            let timer = Marking::new(&log);
            let mut record = PhyRecord::Clean;
            let written = with_hardware(&log, memories, |hardware| {
                crate::analog::i2c::write_field(
                    &timer,
                    hardware,
                    ROUTED_PLACED,
                    &mut record,
                    WaitSite::TrackingField,
                )
            })
            .expect("each memory holds its block's window");
            if idle == HostIdle::AfterEachCommand(oer_portable_time::Duration::from_micros(17)) {
                assert_eq!(written, Ok(()));
                assert_eq!(record, PhyRecord::Clean);
            } else {
                assert_eq!(written, Err(crate::fault::PhyFault::AnalogBus));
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
mod receive;
mod tracking;
mod transmit;
