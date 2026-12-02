//! Today's close and wake, run on the journal of register accesses.

use core::{
    cell::Cell,
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use oer_chips_esp32s31_hal::radio::phy::{
    i2c::{Address, analog_i2c},
    registers::journal::{RadioMemories, ReadyAtOnce, with_hardware},
};
use oer_portable_mmio::journal::{Answers, JournalLog, compare_runs};
use oer_portable_time::Instant;

use super::radio_lifecycle;
use crate::{PhyConfig, PhyState, RomShortDelay};

/// A timer whose time moves by a microsecond at each sample of its settle
/// counter, and whose waits end at once at their deadline: a settle ends
/// after its count of samples, and no poll waits for the time.
#[derive(Default)]
struct Stepping {
    micros: Cell<u64>,
}

impl oer_portable_clock::Clock for Stepping {
    fn now(&self) -> Instant {
        Instant::from_micros(self.micros.get())
    }
}

impl oer_portable_clock::Timer for Stepping {
    fn wait_until(&self, at: Instant) -> impl Future<Output = ()> {
        self.micros.set(self.micros.get().max(at.as_micros()));
        core::future::ready(())
    }
}

impl oer_portable_settle::SettleCounter for Stepping {
    fn cycles(&self, limit: oer_portable_settle::SettleLimit) -> u32 {
        limit.micros()
    }
    fn sample(&self) -> u32 {
        let micros = self.micros.get().wrapping_add(1);
        self.micros.set(micros);
        crate::executor::test_clock::sample_at(Instant::from_micros(micros))
    }
}

impl oer_portable_cooperate::CooperativeTimer for Stepping {
    fn should_yield(&self) -> bool {
        false
    }
}

impl crate::executor::wait::WaitTally for Stepping {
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
    let timer = Stepping::default();
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    with_hardware(log, memories, |hardware| {
        let closed = run(radio_lifecycle::observe_temperature_with_hal::<
            (),
            RomShortDelay,
        >(&timer, &mut (), hardware, &mut state))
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
    let timer = Stepping::default();
    let mut state = PhyState::new(PhyConfig::esp32s31_default());
    let woken = with_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &mut state,
        ))
    })
    .expect("each memory holds its block's window");
    assert_eq!(woken, Ok(()));
}

/// Every wait over at its first read: the hosts idle, the synthesizer
/// ready, and the SDM's sample stable at once.
fn ready_at_once() -> ReadyAtOnce<impl Fn(Address) -> Option<u8> + Clone> {
    ReadyAtOnce::new(|address| {
        (address == analog_i2c::sdm::update_enable::UPDATE_ENABLE.address())
            .then_some(crate::analog::i2c::PHY_I2C_SDM_STABLE_VALUE)
    })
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
        ready_at_once(),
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
        ready_at_once(),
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
            i2c::{Field, Placed},
            registers::{
                analog_master,
                journal::{HostAnswers, HostEnd, HostIdle, RadioMemories, with_hardware},
            },
        },
    };
    use oer_chips_family_registers_analog_i2c::{AnalogField, FieldValue};
    use oer_portable_mmio::journal::{Answers, JournalLog, compare_runs};
    use oer_portable_settle::Unsettled;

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

    const fn end(commands: usize, busy: bool) -> HostEnd {
        HostEnd {
            commands,
            busy_at_last_read: Some(busy),
        }
    }

    fn answers(idle: HostIdle) -> HostAnswers<impl Fn(Address) -> Option<u8> + Copy> {
        HostAnswers::new(idle, |_| Some(ANSWERED))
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

    /// Today's direct completion of `request` over `hardware`, in one
    /// observation settle on `timer`: its outcome, none when the settle
    /// passed.
    fn completed(
        hardware: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
        timer: &Stepping,
        request: PhyColdI2cRequest,
    ) -> Option<PhyColdI2cOutcome> {
        let mut transaction = PhyColdI2cTransaction::new(request);
        let completed = crate::executor::wait::i2c::complete(
            timer,
            &mut transaction,
            PhyColdI2cTransaction::action,
            |transaction, action| {
                match action {
                    PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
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
    }

    /// Today's direct completion of `request`: one observation settle for
    /// the whole request, none when it passed. A field write is two
    /// commands in that one settle, as `0b100518b`'s bus made it.
    fn today<A: Answers>(
        log: &mut JournalLog<A>,
        request: PhyColdI2cRequest,
    ) -> Option<PhyColdI2cOutcome> {
        let memories = RadioMemories::new(log, 0);
        let timer = Stepping::default();
        with_hardware(log, memories, |hardware| {
            completed(hardware, &timer, request)
        })
        .expect("each memory holds its block's window")
    }

    /// Today's direct completions of a field write's two bytes, each in an
    /// observation settle of its own: the byte read, its field replaced, the
    /// byte written; none when either settle passed.
    fn today_by_command<A: Answers>(
        log: &mut JournalLog<A>,
        value: Placed,
    ) -> Option<PhyColdI2cOutcome> {
        let memories = RadioMemories::new(log, 0);
        let timer = Stepping::default();
        with_hardware(log, memories, |hardware| {
            let read = completed(
                hardware,
                &timer,
                PhyColdI2cRequest::read_byte(value.address()),
            )?;
            let PhyColdI2cOutcome::Read { value: byte, .. } = read else {
                panic!("a byte read ends read: {read:?}");
            };
            completed(
                hardware,
                &timer,
                PhyColdI2cRequest::write_byte(value.address(), value.apply(byte)),
            )
        })
        .expect("each memory holds its block's window")
    }

    /// A request, today and on the bus.
    #[derive(Clone, Copy, Debug)]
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
        /// fault with no command and in its first command.
        fn ends(self) -> &'static [(bool, HostEnd)] {
            const ONE: [(bool, HostEnd); 3] = [
                (true, end(1, false)),
                (false, end(0, true)),
                (false, end(1, true)),
            ];
            // A command a window: over these answers, which keep a host busy
            // alike after each command, the read's window runs out first, so
            // the write's own fault needs a host busy longer after the write
            // (the bus's tests, `PerCommand`).
            const TWO: [(bool, HostEnd); 3] = [
                (true, end(2, false)),
                (false, end(0, true)),
                (false, end(1, true)),
            ];
            match self {
                Self::ReadByte | Self::WriteByte | Self::ReadField => &ONE,
                Self::WriteField => &TWO,
            }
        }

        /// Today's completion of the request: a field write's two commands
        /// in a settle each, every other request in one.
        fn today<A: Answers>(self, log: &mut JournalLog<A>) -> Option<PhyColdI2cOutcome> {
            match self {
                Self::WriteField => today_by_command(log, PLACED),
                _ => today(log, self.request()),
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

        /// The bus's transaction over `master`, each command in an observation
        /// settle on `timer`: the byte or field read, none for a write.
        fn on_the_bus<P: oer_portable_mmio::Placement>(
            self,
            master: bus::Master<'_, P>,
            timer: &Stepping,
        ) -> Result<Option<u8>, Fault<Unsettled>> {
            let settle = || observation_settle(timer);
            match self {
                Self::ReadByte => read_byte(master, BYTE, settle()).map(Some),
                Self::WriteByte => write_byte(master, BYTE, ANSWERED, settle()).map(|()| None),
                Self::ReadField => read_field(master, ROUTED_FIELD, settle()).map(Some),
                Self::WriteField => {
                    write_field(master, ROUTED_PLACED, settle(), settle()).map(|()| None)
                }
            }
        }
    }

    /// The bus's transaction of `case` over the PHY's master, each command in
    /// the PHY's observation settle.
    fn on_the_bus<A: Answers>(
        log: &mut JournalLog<A>,
        case: Case,
    ) -> Result<Option<u8>, Fault<Unsettled>> {
        let memories = RadioMemories::new(log, 0);
        let timer = Stepping::default();
        with_hardware(log, memories, |hardware| {
            case.on_the_bus(analog_master(hardware), &timer)
        })
        .expect("each memory holds its block's window")
    }

    #[test]
    fn each_transaction_makes_today_s_accesses_and_ends_as_today() {
        for case in Case::ALL {
            let mut ends = std::collections::BTreeSet::new();
            for idle in HostIdle::every_for(SETTLE_ATTEMPTS) {
                let old = Cell::new(None);
                let new = Cell::new(None);
                let difference = compare_runs(
                    answers(idle),
                    |log| old.set(Some(case.today(log))),
                    |log| {
                        let outcome = on_the_bus(log, case);
                        new.set(Some((outcome, HostEnd::of(&log.accesses()))));
                    },
                );
                assert_eq!(difference, None, "{case:?} {idle:?}");
                let (old, (new, end)) = (old.get().expect("ran"), new.get().expect("ran"));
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
    }

    /// The answers at which a field write ends otherwise than in
    /// `0b100518b`'s one window: a host busy for 10 to 19 reads after each
    /// command. One 20 µs window held both commands up to 9 reads a command;
    /// a window a command holds each up to 19, so these now end done where
    /// they ended in a fault.
    #[test]
    fn a_field_write_ends_otherwise_than_in_one_window_where_one_window_held_two_commands() {
        let changed = HostIdle::every_for(SETTLE_ATTEMPTS)
            .filter(|&idle| {
                let one = today(
                    &mut JournalLog::new(answers(idle)),
                    Case::WriteField.request(),
                );
                let two = on_the_bus(&mut JournalLog::new(answers(idle)), Case::WriteField);
                one.is_some() != two.is_ok()
            })
            .collect::<std::vec::Vec<_>>();
        assert_eq!(
            changed,
            (10..=19)
                .map(HostIdle::AfterEachCommand)
                .collect::<std::vec::Vec<_>>()
        );
        for idle in (10..=19).map(HostIdle::AfterEachCommand) {
            assert_eq!(
                on_the_bus(&mut JournalLog::new(answers(idle)), Case::WriteField),
                Ok(None),
                "{idle:?}"
            );
        }
    }

    /// The PHY's field write over a host that takes fifteen observations a
    /// command ends done, in an observation settle a command; one that
    /// outlasts the settle ends in the bus's fault, written to the record.
    #[test]
    fn the_phy_s_field_write_gives_each_command_its_observation_settle() {
        use crate::record::{ExhaustedWait, PhyRecord, Transaction, WaitSite};
        for idle in [15, SETTLE_ATTEMPTS + 1].map(HostIdle::AfterEachCommand) {
            let mut log = JournalLog::new(answers(idle));
            let memories = RadioMemories::new(&mut log, 0);
            let timer = Stepping::default();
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
            if idle == HostIdle::AfterEachCommand(15) {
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
