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
            &timer, hardware, &state,
        ));
        Outcomes { closed, woken }
    })
    .expect("each memory holds its block's window")
}

/// Today's wake alone, over the chip's blocks added to `log`.
fn wake<A: Answers>(log: &mut JournalLog<A>) {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let state = PhyState::new(PhyConfig::esp32s31_default());
    let woken = with_hardware(log, memories, |hardware| {
        run(radio_lifecycle::execute_rf_wake_with_hal::<RomShortDelay>(
            &timer, hardware, &state,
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

    /// Today's direct completion of `request` in one observation settle:
    /// its outcome, none when the settle passed.
    fn today<A: Answers>(
        log: &mut JournalLog<A>,
        request: PhyColdI2cRequest,
    ) -> Option<PhyColdI2cOutcome> {
        let memories = RadioMemories::new(log, 0);
        let timer = Stepping::default();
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

        /// Where the transaction may end: done, or its fault with no
        /// command and in each command; for a field write, also between
        /// the read's end and the write's start.
        fn ends(self) -> &'static [(bool, HostEnd)] {
            const ONE: [(bool, HostEnd); 3] = [
                (true, end(1, false)),
                (false, end(0, true)),
                (false, end(1, true)),
            ];
            const TWO: [(bool, HostEnd); 5] = [
                (true, end(2, false)),
                (false, end(0, true)),
                (false, end(1, true)),
                (false, end(1, false)),
                (false, end(2, true)),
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
            settle: oer_portable_settle::Settle<'_, Stepping>,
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
        let timer = Stepping::default();
        with_hardware(log, memories, |hardware| {
            case.on_the_bus(analog_master(hardware), observation_settle(&timer))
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
                    |log| old.set(Some(today(log, case.request()))),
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
}

/// The PBUS procedures and the masked field write against today's machines
/// and their drivers, as the tree drives them, over the same answers.
mod transports {
    use core::cell::Cell;

    use oer_chips_esp32s31_hal::{
        peripherals::analog_bus::{Request, routed_field, write_field},
        radio::phy::{
            pbus::{ForceTest, PbusPath, PbusPoint, Selector},
            registers::{
                analog_master,
                journal::{
                    HostAnswers, HostEnd, HostIdle, PbusAnswers, PbusEnd, RadioMemories,
                    WifiBasebandEnabled, with_hardware,
                },
            },
        },
    };
    use oer_chips_family_registers_analog_i2c::FieldValue;
    use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog, compare_runs};

    use super::{Address, Stepping, analog_i2c, radio_lifecycle, run};
    use crate::{
        RomShortDelay,
        analog::pbus::{self as pbus, ForceTxRx, memory},
        executor::wait::poll::observation_settle,
        fault::PhyFault,
        record::{PhyRecord, WaitSite},
    };

    /// The observation settle's attempts on the stepping counter.
    const WINDOW: u32 = 20;

    /// The two runs agree: the same accesses, or, where today's form waits
    /// longer than the new window, today's run goes on past the new run's
    /// end with reads alone. Which of the two it was.
    #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
    enum Agreement {
        Same,
        TodayWaitsLonger,
    }

    fn agree<A: Answers + Clone>(
        answers: A,
        today: impl FnOnce(&mut JournalLog<A>),
        new: impl FnOnce(&mut JournalLog<A>),
    ) -> Agreement {
        let mut old_log = JournalLog::new(answers.clone());
        today(&mut old_log);
        let mut new_log = JournalLog::new(answers);
        new(&mut new_log);
        let (old, new): (std::vec::Vec<Access>, std::vec::Vec<Access>) =
            (old_log.accesses(), new_log.accesses());
        match old.get(..new.len()) {
            Some(prefix) if prefix == new.as_slice() && old.len() == new.len() => Agreement::Same,
            Some(prefix) if prefix == new.as_slice() => {
                // Today's form observes on where the new window ran out.
                assert_eq!(
                    old.get(new.len()).map(|access| access.direction),
                    Some(Direction::Read),
                    "today's run goes on with a write at the new run's end"
                );
                Agreement::TodayWaitsLonger
            }
            _ => panic!(
                "the runs part: {:?}",
                oer_portable_mmio::journal::first_difference(&old, &new)
            ),
        }
    }

    /// PBUS's answers, the Wi-Fi baseband read disabled or enabled.
    #[derive(Clone, Copy, Debug)]
    struct WifiBaseband(bool, PbusAnswers);

    impl Answers for WifiBaseband {
        fn answer(&self, read: &oer_portable_mmio::journal::Read<'_>) -> u32 {
            match self {
                Self(true, answers) => WifiBasebandEnabled(*answers).answer(read),
                Self(false, answers) => answers.answer(read),
            }
        }
    }

    /// Every PBUS answer the comparisons run over.
    fn pbus_answers() -> impl Iterator<Item = PbusAnswers> {
        HostIdle::every_for(WINDOW)
            .map(PbusAnswers::Idle)
            .chain((0..12).map(PbusAnswers::StuckFrom))
    }

    #[test]
    fn the_clear_makes_the_wake_s_accesses_and_ends_as_it() {
        let mut ends = std::collections::BTreeSet::new();
        for baseband in [false, true] {
            for answers in pbus_answers() {
                let old = Cell::new(None);
                let new = Cell::new(None);
                let difference = compare_runs(
                    WifiBaseband(baseband, answers),
                    |log| {
                        let memories = RadioMemories::new(log, 0);
                        let timer = Stepping::default();
                        old.set(Some(
                            with_hardware(log, memories, |hardware| {
                                radio_lifecycle::clear_wake_pbus::<RomShortDelay, _>(
                                    &timer, hardware,
                                )
                            })
                            .expect("each memory holds its block's window"),
                        ));
                    },
                    |log| {
                        let memories = RadioMemories::new(log, 0);
                        let timer = Stepping::default();
                        let mut record = PhyRecord::Clean;
                        let cleared = with_hardware(log, memories, |hardware| {
                            pbus::pbus_clear::<RomShortDelay, _>(
                                &timer,
                                hardware,
                                &mut record,
                                WaitSite::WakePbusClear,
                            )
                        })
                        .expect("each memory holds its block's window");
                        new.set(Some((cleared, PbusEnd::of(&log.accesses()))));
                    },
                );
                assert_eq!(difference, None, "{baseband} {answers:?}");
                let (old, (new, end)) = (old.get().expect("ran"), new.get().expect("ran"));
                match (old, new) {
                    (Ok(()), Ok(())) => {}
                    (Err(crate::PhyTargetPortError::HardwareEdgeTimedOut), Err(PhyFault::Pbus)) => {
                    }
                    (old, new) => panic!("{baseband} {answers:?}: today {old:?}, new {new:?}"),
                }
                ends.insert((baseband, new.is_ok(), end.commands));
            }
        }
        // Done without the pulse and with it, and a fault at each of the
        // twelve force tests.
        for baseband in [false, true] {
            assert!(ends.contains(&(baseband, true, 12)), "{baseband}: {ends:?}");
            for command in 1..=12 {
                assert!(
                    ends.contains(&(baseband, false, command)),
                    "{baseband} {command}: {ends:?}"
                );
            }
        }
    }

    #[test]
    fn a_force_and_a_release_make_the_wake_s_accesses() {
        for (force, enabled) in [(ForceTxRx::Hold, true), (ForceTxRx::Release, false)] {
            let difference = compare_runs(
                PbusAnswers::Idle(HostIdle::AtFirstRead),
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    let timer = Stepping::default();
                    with_hardware(log, memories, |hardware| {
                        radio_lifecycle::force_wake_txrx::<RomShortDelay, _>(
                            &timer, hardware, enabled,
                        )
                    })
                    .expect("each memory holds its block's window")
                    .expect("today's force has no failure");
                },
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    let timer = Stepping::default();
                    with_hardware(log, memories, |hardware| {
                        pbus::force_txrx::<RomShortDelay, _>(&timer, hardware, force);
                    })
                    .expect("each memory holds its block's window");
                },
            );
            assert_eq!(difference, None, "{force:?}");
        }
    }

    #[test]
    fn the_table_and_its_boundaries_make_today_s_accesses() {
        use memory::{
            PhyPbusMemoryAction, PhyPbusMemoryMmioBinding, PhyPbusMemoryParameters,
            PhyPbusMemoryTransition,
        };
        for (parameter_002, parameter_014) in [(0, 0), (0x42, 0x17), (0xff, 0xff)] {
            let parameters = PhyPbusMemoryParameters {
                parameter_002,
                parameter_014,
            };
            let difference = compare_runs(
                PbusAnswers::Idle(HostIdle::AtFirstRead),
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    with_hardware(log, memories, |hardware| {
                        // As the cold driver drives it: an entry an edge.
                        let mut transition = PhyPbusMemoryTransition::new(parameters);
                        while let PhyPbusMemoryAction::Program(_) = transition.action() {
                            let completion = PhyPbusMemoryMmioBinding::new(transition.action())
                                .expect("a program action lowers")
                                .execute_target(hardware)
                                .expect("every entry fits");
                            transition.advance(completion).expect("in order");
                        }
                        radio_lifecycle::restore_wake_pbus_boundaries(hardware)
                            .expect("every boundary fits");
                    })
                    .expect("each memory holds its block's window");
                },
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    with_hardware(log, memories, |hardware| {
                        memory::pbus_memory(hardware, parameters);
                        memory::pbus_boundary_restore(hardware);
                    })
                    .expect("each memory holds its block's window");
                },
            );
            assert_eq!(difference, None, "{parameters:?}");
        }
    }

    #[test]
    fn a_parent_s_force_test_makes_the_awaited_form_s_accesses_in_its_window() {
        use crate::rx::saturation::{PhyRxSaturationAction, PhyRxSaturationPbusBinding};
        let old_command = crate::analog::pbus::PhyPbusForceTest::new(4, 2, 1);
        let command = ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1);
        let mut agreements = std::collections::BTreeSet::new();
        for answers in HostIdle::every_for(WINDOW).map(PbusAnswers::Idle) {
            let old = Cell::new(None);
            let new = Cell::new(None);
            let agreement = agree(
                answers,
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    old.set(Some(
                        with_hardware(log, memories, |hardware| {
                            let binding = PhyRxSaturationPbusBinding::new(
                                PhyRxSaturationAction::ForcePbus(old_command),
                            )
                            .expect("a force test lowers");
                            run(crate::target_executor::complete_rx_saturation_pbus(
                                binding,
                                hardware,
                                |_, _| core::future::ready(Ok(())),
                            ))
                        })
                        .expect("each memory holds its block's window"),
                    ));
                },
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    let timer = Stepping::default();
                    let mut record = PhyRecord::Clean;
                    new.set(Some(
                        with_hardware(log, memories, |hardware| {
                            pbus::force(
                                &timer,
                                hardware,
                                command,
                                &mut record,
                                WaitSite::RxSaturation,
                            )
                        })
                        .expect("each memory holds its block's window"),
                    ));
                },
            );
            use crate::rx::saturation::PhyRxSaturationCompletion as Completion;
            match (old.get().expect("ran"), new.get().expect("ran"), &agreement) {
                (Ok(Completion::PbusCompleted(_)), Ok(()), Agreement::Same) => {}
                // The new window ran out where today's awaited form waits on:
                // it completes later, or never.
                (Ok(_), Err(PhyFault::Pbus), Agreement::TodayWaitsLonger) => {}
                (old, new, agreement) => {
                    panic!("{answers:?}: today {old:?}, new {new:?}, {agreement:?}")
                }
            }
            agreements.insert(agreement);
        }
        assert_eq!(agreements.len(), 2, "{agreements:?}");
    }

    const FIELD: crate::analog::i2c::Field =
        analog_i2c::txrf::wifi_tx_temperature_tracking_0::WIFI_TX_TEMPERATURE_TRACKING_0;
    const VALUE: u8 = 3;
    const ROUTED: FieldValue<Request> = match routed_field(FIELD) {
        Some(field) => match field.place(VALUE) {
            Some(value) => value,
            None => panic!("the value fits the field"),
        },
        None => panic!("a host serves the field's block"),
    };

    #[test]
    fn the_field_write_makes_the_masked_write_s_accesses_in_its_window() {
        use oer_chips_family_drivers_regi2c::{Action, Completion};
        let answers = |idle| HostAnswers::new(idle, |_: Address| Some(0b1010_0101));
        let mut reached = std::collections::BTreeSet::new();
        for idle in HostIdle::every_for(WINDOW) {
            let old = Cell::new(None);
            let new = Cell::new(None);
            let agreement = agree(
                answers(idle),
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    old.set(Some(
                        with_hardware(log, memories, |hardware| {
                            // As the parents drive it: each of its actions
                            // lowered and completed by the awaited form.
                            let mut write = crate::analog::i2c::field_write(FIELD, VALUE);
                            loop {
                                let action = write.action();
                                if let Action::Complete(()) = action {
                                    return Ok(());
                                }
                                let binding =
                                    crate::analog::i2c::MaskedI2cWriteBinding::new(action)
                                        .expect("a read or a write lowers");
                                let completion: Completion<Address> =
                                    run(crate::target_executor::complete_masked_i2c(
                                        binding,
                                        hardware,
                                        |_, _| core::future::ready(Ok(())),
                                    ))?;
                                write.advance(completion).expect("in order");
                            }
                        })
                        .expect("each memory holds its block's window"),
                    ));
                },
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    let timer = Stepping::default();
                    let written = with_hardware(log, memories, |hardware| {
                        write_field(analog_master(hardware), ROUTED, observation_settle(&timer))
                    })
                    .expect("each memory holds its block's window");
                    new.set(Some((written.is_ok(), HostEnd::of(&log.accesses()))));
                },
            );
            let (old, (new, end)): (Result<(), crate::PhyTargetPortError>, _) =
                (old.get().expect("ran"), new.get().expect("ran"));
            match (old, new, &agreement) {
                (Ok(()), true, Agreement::Same) => {}
                (_, false, Agreement::TodayWaitsLonger) => {}
                (old, new, agreement) => {
                    panic!("{idle:?}: today {old:?}, new {new}, {agreement:?}")
                }
            }
            reached.insert((new, end));
        }
        // Done; the fault before the first command, in each command, and
        // between the read's end and the write's start.
        for place in [
            (
                true,
                HostEnd {
                    commands: 2,
                    busy_at_last_read: Some(false),
                },
            ),
            (
                false,
                HostEnd {
                    commands: 0,
                    busy_at_last_read: Some(true),
                },
            ),
            (
                false,
                HostEnd {
                    commands: 1,
                    busy_at_last_read: Some(true),
                },
            ),
            (
                false,
                HostEnd {
                    commands: 1,
                    busy_at_last_read: Some(false),
                },
            ),
            (
                false,
                HostEnd {
                    commands: 2,
                    busy_at_last_read: Some(true),
                },
            ),
        ] {
            assert!(
                reached.contains(&place),
                "{place:?} not reached: {reached:?}"
            );
        }
    }
}
