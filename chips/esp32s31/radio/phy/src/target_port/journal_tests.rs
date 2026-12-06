//! Today's close and wake, run on the journal of register accesses over
//! the devices' models.

use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_chips_esp32s31_hal::radio::phy::{
    devices::{
        AnalogAsWritten, AnalogMaster, AnalogSpace, HostScript, PbusScript, PhyDevices,
        WifiBaseband,
    },
    i2c::{Address, analog_i2c},
    registers::journal::{
        FrequencyAnswers, FrequencyReady, HostIdle, RadioMemories, with_hardware,
    },
};
use oer_portable_time::Instant;
use oer_portable_time_virtual::VirtualCounter;
use oer_tools_test_journal::{Answers, AsWritten, JournalLog, compare_runs};

use super::radio_lifecycle;
use crate::{PhyConfig, PhyState, RomShortDelay};

/// A timer over a run's time: each sample of its settle counter moves it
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
fn close_and_wake<A: Answers>(log: &mut JournalLog<A>) -> Outcomes {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = Stepping(log.time());
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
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
fn wake<A: Answers>(log: &mut JournalLog<A>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let timer = Stepping(log.time());
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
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
type Devices = PhyDevices<FrequencyAnswers<AsWritten>, SdmStable>;

/// Every wait over at its first read: the hosts and PBUS idle, the
/// baseband enabled, the synthesizer ready and the SDM's sample stable at
/// once. The MAC's local time reads as written: its one read on these
/// paths, at the software frequency boundary, keeps no value.
fn ready_at_once() -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            SdmStable(AnalogAsWritten::new(0)),
        ),
        FrequencyAnswers {
            ready: FrequencyReady::After(0),
            rest: AsWritten,
        },
    )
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
    let close_first = log.accesses();
    let mut log = JournalLog::new(ready_at_once());
    wake(&mut log);
    let wake_first = log.accesses();
    let difference = compare_runs(
        ready_at_once,
        |log| {
            close_and_wake(log);
        },
        wake,
    )
    .expect("a close's first access is not a wake's");
    assert_eq!(difference.index, 0);
    assert_eq!(
        difference.first,
        close_first
            .first()
            .copied()
            .map(oer_tools_test_journal::Entry::Access)
    );
    assert_eq!(
        difference.second,
        wake_first
            .first()
            .copied()
            .map(oer_tools_test_journal::Entry::Access)
    );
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
    let mut log = JournalLog::new(ready_at_once());
    direct(&mut log);
    assert!(!log.accesses().is_empty());
}

/// The analog bus's whole transactions against today's direct completion
/// (`executor/wait/i2c.rs`) of the same request, over the same answers.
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
    use oer_tools_test_journal::{Answers, AsWritten, JournalLog, compare_runs};

    use super::{Address, Stepping, analog_i2c};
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
                &mut JournalLog::new(answers(HostIdle::AtFirstRead)),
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

    /// Today's direct completion of `request` in one observation settle:
    /// its outcome, none when the settle passed.
    fn today<A: Answers>(
        log: &mut JournalLog<A>,
        request: PhyColdI2cRequest,
    ) -> Option<PhyColdI2cOutcome> {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let timer = Stepping(log.time());
        with_hardware(log, memories, |hardware| {
            let mut transaction = PhyColdI2cTransaction::new(request);
            let completed = crate::executor::wait::i2c::complete(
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
        fn on_the_bus<P: oer_portable_mmio::Placement>(
            self,
            master: bus::Master<'_, P>,
            settle: oer_portable_settle::Settle<'_, Stepping<'_>>,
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
        log: &mut JournalLog<A>,
        case: Case,
    ) -> Result<Option<u8>, Fault<Unsettled>> {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let timer = Stepping(log.time());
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
                let difference = compare_runs(
                    || answers(idle),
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
            let mut log = JournalLog::new(answers(idle));
            let memories = RadioMemories::new(&mut log, 0);
            let timer = Stepping(log.time());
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

mod iq;
mod receive;
mod transmit;
