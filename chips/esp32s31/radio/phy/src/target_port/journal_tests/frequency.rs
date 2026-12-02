//! The RFPLL's and the frequency's procedures against today's machines,
//! over the same answers on the journal.
//!
//! Today's executor (`executor::step`) runs on the chip's placement alone,
//! so today's machines are driven here by their own bindings and today's
//! transactions: an RFPLL or channel-frequency bus edge by its
//! `PhyColdI2cTransaction` within today's attempt budget
//! ([`crate::HARDWARE_EDGE_LIMIT`], as `executor::step::i2c::Counted`
//! spends it), a D-code edge by `complete_dcode_i2c`, an MMIO edge by its
//! binding's `execute_target` with today's ready limit, a memory edge by
//! `complete_memory`. The wake's two stretches run as the wake runs them.

use core::cell::Cell;
use std::vec::Vec;

use oer_chips_esp32s31_hal::{
    radio::phy::registers::journal::{
        CountedHostAnswers, FrequencyAnswers, FrequencyReady, HostAnswers, HostEnd, HostIdle,
        RadioMemories, with_hardware,
    },
    system::owner::SharedPhyAccess,
};
use oer_portable_mmio::journal::{Access, Answers, Direction, JournalLog, first_difference};

use super::{Address, Stepping, analog_i2c, radio_lifecycle, run};
use crate::{
    HARDWARE_EDGE_LIMIT, PhyTargetPortError, RomShortDelay,
    analog::{
        dcode::{
            self, PhyDcodeAction, PhyDcodeExternalBinding, PhyDcodeFailure, PhyDcodeOutcome,
            PhyDcodeParameters, PhyDcodeTransition,
        },
        frequency::{
            self, PhyChannelFrequencyInitAction, PhyChannelFrequencyInitCompletion,
            PhyChannelFrequencyInitOutcome, PhyChannelFrequencyInitRequest,
            PhyChannelFrequencyInitTransition, PhyFrequencyCapCorrection,
            PhyFrequencyCapMemoryAction, PhyFrequencyCapMemoryOutcome,
            PhyFrequencyCapMemoryRequest, PhyFrequencyCapMemoryTransition, PhyFrequencyI2cAction,
            PhyFrequencyI2cCompletion, PhyFrequencyI2cRequest, PhyFrequencyTableAction,
            PhyFrequencyTableCompletion, PhyFrequencyTableParameters, PhyFrequencyTableRequest,
            PhyFrequencyTableTransition,
        },
        rfpll::{
            self, RfpllFrequencyAction, RfpllFrequencyCompletion, RfpllFrequencyExternalBinding,
            RfpllFrequencyFailure, RfpllFrequencyOutcome, RfpllFrequencyRequest,
            RfpllFrequencyTransition, table_frequency,
        },
    },
    calibration::cold::{
        PhyColdI2cAction, PhyColdI2cError, PhyColdI2cOutcome, PhyColdI2cRequest,
        PhyColdI2cTransaction,
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The observation settle's attempts on the stepping counter.
const WINDOW: u32 = 20;

/// The two runs agree: the same accesses, or, where today's attempts
/// outlast the new window, today's run goes on past the new run's end with
/// a read.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Agreement {
    Same,
    TodayWaitsLonger,
}

fn agreement(old: &[Access], new: &[Access]) -> Agreement {
    match old.get(..new.len()) {
        Some(prefix) if prefix == new && old.len() == new.len() => Agreement::Same,
        Some(prefix) if prefix == new => {
            assert_eq!(
                old.get(new.len()).map(|access| access.direction),
                Some(Direction::Read),
                "today's run goes on with a write at the new run's end"
            );
            Agreement::TodayWaitsLonger
        }
        _ => panic!("the runs part: {:?}", first_difference(old, new)),
    }
}

/// Runs `today` and `new` over the same answers, each on its own journal:
/// their agreement, and the new run's accesses.
fn compare<A: Answers + Clone>(
    answers: A,
    today: impl FnOnce(&mut JournalLog<A>),
    new: impl FnOnce(&mut JournalLog<A>),
) -> (Agreement, Vec<Access>) {
    let mut old_log = JournalLog::new(answers.clone());
    today(&mut old_log);
    let mut new_log = JournalLog::new(answers);
    new(&mut new_log);
    let (old, new) = (old_log.accesses(), new_log.accesses());
    (agreement(&old, &new), new)
}

/// Today's bus edge spent: its attempt budget ran out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Spent;

/// Today's RFPLL and channel-frequency bus edge: each start and each
/// completion sample spends one of `HARDWARE_EDGE_LIMIT` attempts.
fn counted(
    registers: &mut impl SharedPhyAccess,
    transaction: &mut PhyColdI2cTransaction,
) -> Result<PhyColdI2cOutcome, Spent> {
    let mut remaining = HARDWARE_EDGE_LIMIT;
    loop {
        let action = transaction.action();
        if let PhyColdI2cAction::Complete(outcome) = action {
            return Ok(outcome);
        }
        remaining = remaining.checked_sub(1).ok_or(Spent)?;
        match action {
            PhyColdI2cAction::StartRead { .. } | PhyColdI2cAction::StartWrite { .. } => {
                match transaction.start_target(registers) {
                    Ok(()) | Err(PhyColdI2cError::BusyAtStart) => {}
                    Err(error) => panic!("today's transaction starts: {error:?}"),
                }
            }
            _ => {
                transaction
                    .observe_target_edge(registers)
                    .expect("today's transaction takes its edges in order");
            }
        }
    }
}

fn counted_request(
    registers: &mut impl SharedPhyAccess,
    request: PhyColdI2cRequest,
) -> Result<PhyColdI2cOutcome, Spent> {
    counted(registers, &mut PhyColdI2cTransaction::new(request))
}

/// One edge of today's RFPLL machine, as `executor::step::io` completes it.
fn today_rfpll_edge(
    registers: &mut impl SharedPhyAccess,
    action: RfpllFrequencyAction,
) -> Result<RfpllFrequencyCompletion, Spent> {
    match RfpllFrequencyExternalBinding::lower(action).expect("a nonterminal action") {
        RfpllFrequencyExternalBinding::I2c(mut binding) => {
            counted(registers, binding.transaction_mut())?;
            Ok(binding
                .into_completion()
                .expect("a completed transaction completes its binding"))
        }
        RfpllFrequencyExternalBinding::Timer(binding) => Ok(binding.into_completion()),
        RfpllFrequencyExternalBinding::Mmio(binding) => Ok(
            if matches!(binding.action(), RfpllFrequencyAction::ReadChannelReady { samples }
                if samples >= crate::target_port::CHANNEL_READY_SAMPLE_LIMIT)
            {
                RfpllFrequencyCompletion::ChannelReadyTimedOut
            } else {
                binding.execute_target(registers)
            },
        ),
    }
}

/// Today's RFPLL machine to its end: its terminal action.
fn today_rfpll(
    registers: &mut impl SharedPhyAccess,
    mut transition: RfpllFrequencyTransition,
) -> Result<RfpllFrequencyAction, Spent> {
    loop {
        let action = transition.action();
        if matches!(
            action,
            RfpllFrequencyAction::Complete(_) | RfpllFrequencyAction::Failed(_)
        ) {
            return Ok(action);
        }
        let completion = today_rfpll_edge(registers, action)?;
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

/// When the lock status reads locked: from the read that follows this
/// many lock reads of the run, or never.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Lock {
    SeenAt(u32),
    Never,
}

/// What the RFPLL's analog bytes read: when the lock is seen, the
/// calibrated capacitor, and the search's status: accepted for its first
/// reads, then `status`.
#[derive(Clone, Copy, Debug)]
struct Synthesizer {
    lock: Lock,
    calibrated: u16,
    accepted_first: u32,
    status: u8,
}

impl Synthesizer {
    /// The byte a read of `address` finds after `earlier` reads of it.
    fn byte(self, address: Address, earlier: u32) -> Option<u8> {
        use analog_i2c::rfpll::{calibrated_capacitor_low, capacitor_search_status, lock_status};
        let [low, high] = self.calibrated.to_le_bytes();
        if address == lock_status::ADDRESS {
            let locked = match self.lock {
                Lock::SeenAt(reads) => earlier >= reads,
                Lock::Never => false,
            };
            let lock = lock_status::LOCK_STATUS
                .place(u8::from(locked))
                .expect("one bit");
            let high = lock_status::CALIBRATED_CAPACITOR_HIGH
                .place(high)
                .expect("the capacitor's ninth bit");
            Some(high.apply(lock.apply(0)))
        } else if address == calibrated_capacitor_low::ADDRESS {
            Some(low)
        } else if address == capacitor_search_status::ADDRESS {
            let status = if earlier < self.accepted_first {
                0
            } else {
                self.status
            };
            capacitor_search_status::CAPACITOR_SEARCH_STATUS
                .place(status)
                .map(|status| status.apply(0))
        } else {
            None
        }
    }

    fn answers(
        self,
        idle: HostIdle,
    ) -> CountedHostAnswers<impl Fn(Address, u32) -> Option<u8> + Copy> {
        CountedHostAnswers::new(idle, move |address, earlier| self.byte(address, earlier))
    }

    /// Answers stuck from `command` on; the bytes as their first read finds
    /// them.
    fn stuck_from(self, command: usize) -> HostAnswers<impl Fn(Address) -> Option<u8> + Copy> {
        HostAnswers::stuck_from(command, move |address| self.byte(address, 0))
    }

    const fn new(lock: Lock, calibrated: u16, accepted_first: u32, status: u8) -> Self {
        Self {
            lock,
            calibrated,
            accepted_first,
            status,
        }
    }

    /// Each search over every host answer, its lock seen at once and never:
    /// all accepted (Down 30, Up past the code), bounded below (Down at two
    /// boundaries, Up 30), bounded above (Down 30, Up at two boundaries),
    /// an unknown status (30 each), three accepted then bounded below, and
    /// an initial code at either end.
    fn swept() -> impl Iterator<Item = Self> {
        [Lock::SeenAt(0), Lock::Never].into_iter().flat_map(|lock| {
            [
                (0x0c8, 0, 0),
                (0x0c8, 0, 1),
                (0x0c8, 0, 2),
                (0x0c8, 0, 3),
                (0x0c8, 3, 1),
                (0x1fe, 0, 1),
                (0x001, 0, 0),
            ]
            .into_iter()
            .map(move |(calibrated, accepted_first, status)| {
                Self::new(lock, calibrated, accepted_first, status)
            })
        })
    }

    /// The lock seen at a later read, at the poll's last and one past it,
    /// with the hosts idle.
    const LATE_LOCKS: [Self; 3] = [
        Self::new(Lock::SeenAt(4), 0x0c8, 0, 1),
        Self::new(Lock::SeenAt(99), 0x0c8, 0, 1),
        Self::new(Lock::SeenAt(100), 0x0c8, 0, 1),
    ];

    /// A short run: lock seen at once, the search two samples down and one
    /// up.
    const SHORT: Self = Self::new(Lock::SeenAt(0), 0x1fe, 0, 1);
}

const DIRECT: RfpllFrequencyRequest = RfpllFrequencyRequest {
    crystal_selector: 1,
    frequency_code: 0x985,
    offset: 3,
};

/// The direct procedure's run: its result and record.
type Direct = (Result<RfpllFrequencyOutcome, PhyFault>, PhyRecord);

fn new_direct<A: Answers>(log: &mut JournalLog<A>) -> Direct {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        rfpll::set_frequency::<RomShortDelay, _>(
            &timer,
            hardware,
            DIRECT,
            &mut record,
            WaitSite::ChannelFrequencyInit,
        )
    })
    .expect("each memory holds its block's window");
    (result, record)
}

fn today_direct<A: Answers>(log: &mut JournalLog<A>) -> Result<RfpllFrequencyAction, Spent> {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, |hardware| {
        today_rfpll(hardware, RfpllFrequencyTransition::new(DIRECT))
    })
    .expect("each memory holds its block's window")
}

/// The direct run's endings agree; a lock not seen is recorded and goes on.
fn direct_ends_as_today(
    agreement: Agreement,
    today: Result<RfpllFrequencyAction, Spent>,
    (new, record): Direct,
) {
    match (agreement, today, new) {
        (Agreement::Same, Ok(RfpllFrequencyAction::Complete(today)), Ok(new)) => {
            assert_eq!(today, new);
            let expected = (!new.lock_observed)
                .then_some((WaitSite::ChannelFrequencyInit, Transaction::RfpllLock));
            assert_eq!(
                record.last().map(|last| (last.site, last.transaction)),
                expected
            );
        }
        (_, _, Err(PhyFault::AnalogBus)) => {
            assert!(matches!(
                record.last().map(|last| (last.site, last.transaction)),
                Some((WaitSite::ChannelFrequencyInit, Transaction::AnalogBus(_)))
            ));
        }
        (agreement, today, new) => {
            panic!("{agreement:?}: today {today:?}, new {new:?}")
        }
    }
}

#[test]
fn the_direct_frequency_makes_today_s_accesses_and_ends_as_today() {
    let mut ends = Vec::new();
    let runs = Synthesizer::swept()
        .flat_map(|synthesizer| HostIdle::every_for(WINDOW).map(move |idle| (synthesizer, idle)))
        .chain(
            Synthesizer::LATE_LOCKS
                .into_iter()
                .map(|synthesizer| (synthesizer, HostIdle::AtFirstRead)),
        );
    for (synthesizer, idle) in runs {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            synthesizer.answers(idle),
            |log| today.set(Some(today_direct(log))),
            |log| new.set(Some(new_direct(log))),
        );
        let new = new.get().expect("ran");
        ends.push((
            synthesizer.lock,
            new.0
                .map(|outcome| (outcome.lock_observed, outcome.accepted_cap_samples)),
            HostEnd::of(&accesses).commands,
        ));
        direct_ends_as_today(agreement, today.get().expect("ran"), new);
    }
    let done = |lock, observed, accepted| {
        ends.iter()
            .any(|end| end.0 == lock && end.1 == Ok((observed, accepted)))
    };
    // The lock seen at once, at a later read and at the poll's last, and
    // not within the poll, which goes on.
    assert!(done(Lock::SeenAt(4), true, 0), "{ends:?}");
    assert!(done(Lock::SeenAt(99), true, 0), "{ends:?}");
    assert!(done(Lock::SeenAt(100), false, 0), "{ends:?}");
    for (lock, observed) in [(Lock::SeenAt(0), true), (Lock::Never, false)] {
        // A search with none accepted, some and every sample, and a fault
        // before the first command and in it. Each wait has its own settle,
        // so over these answers, alike after every command, a field's read
        // runs out before its write: the write's own fault is the bus's
        // tests' (`PerCommand`).
        for accepted in [0, 3, 60] {
            assert!(
                done(lock, observed, accepted),
                "{lock:?} {accepted}: {ends:?}"
            );
        }
        for commands in [0, 1] {
            assert!(
                ends.contains(&(lock, Err(PhyFault::AnalogBus), commands)),
                "{lock:?} {commands}: {ends:?}"
            );
        }
    }
}

#[test]
fn the_direct_frequency_stops_at_each_command_as_today() {
    let whole = {
        let mut log = JournalLog::new(Synthesizer::SHORT.answers(HostIdle::AtFirstRead));
        let (result, _) = new_direct(&mut log);
        assert!(result.is_ok());
        HostEnd::of(&log.accesses()).commands
    };
    for command in 0..whole {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            Synthesizer::SHORT.stuck_from(command),
            |log| today.set(Some(today_direct(log))),
            |log| new.set(Some(new_direct(log))),
        );
        assert_eq!(agreement, Agreement::TodayWaitsLonger, "{command}");
        assert_eq!(today.get(), Some(Err(Spent)), "{command}");
        let new = new.get().expect("ran");
        assert_eq!(new.0, Err(PhyFault::AnalogBus), "{command}");
        assert_eq!(
            HostEnd::of(&accesses),
            HostEnd {
                commands: command + 1,
                busy_at_last_read: Some(true)
            },
            "{command}"
        );
        direct_ends_as_today(
            agreement,
            Ok(RfpllFrequencyAction::Complete(DIRECT_UNUSED)),
            new,
        );
    }
}

/// A complete outcome the faulted runs above do not compare.
const DIRECT_UNUSED: RfpllFrequencyOutcome = RfpllFrequencyOutcome {
    lock_observed: true,
    initial_cap: 0,
    final_cap: 0,
    accepted_cap_samples: 0,
};

/// The frequency-ready answers the table form runs over: at once, after a
/// few samples, at the poll's last sample, one past it, and never.
fn ready_answers() -> [FrequencyReady; 5] {
    [
        FrequencyReady::After(0),
        FrequencyReady::After(3),
        FrequencyReady::After(rfpll::FREQUENCY_READY_SAMPLES - 1),
        FrequencyReady::After(rfpll::FREQUENCY_READY_SAMPLES),
        FrequencyReady::Never,
    ]
}

#[test]
fn the_table_frequency_makes_today_s_accesses_and_ends_as_today() {
    // Channel 14 and its MHz, and a channel within the table.
    for (code, frequency) in [
        (14, table_frequency!(14)),
        (2_484, table_frequency!(2_484)),
        (6, table_frequency!(6)),
    ] {
        for ready in ready_answers() {
            let answers = FrequencyAnswers {
                ready,
                rest: HostAnswers::new(HostIdle::AtFirstRead, |_| None),
            };
            let today = Cell::new(None);
            let new = Cell::new(None);
            let (agreement, _) = compare(
                answers,
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    today.set(Some(
                        with_hardware(log, memories, |hardware| {
                            today_rfpll(
                                hardware,
                                RfpllFrequencyTransition::channel(RfpllFrequencyRequest {
                                    crystal_selector: 0,
                                    frequency_code: code,
                                    offset: 0,
                                }),
                            )
                        })
                        .expect("each memory holds its block's window"),
                    ));
                },
                |log| {
                    let memories = RadioMemories::new(log, 0);
                    let timer = Stepping::default();
                    let mut record = PhyRecord::Clean;
                    let result = with_hardware(log, memories, |hardware| {
                        rfpll::set_table_frequency::<RomShortDelay, _>(
                            &timer,
                            hardware,
                            frequency,
                            &mut record,
                            WaitSite::RxProgramFrequency,
                        )
                    })
                    .expect("each memory holds its block's window");
                    new.set(Some((result, record, timer.micros.get())));
                },
            );
            assert_eq!(agreement, Agreement::Same, "{code} {ready:?}");
            let (new, record, micros) = new.get().expect("ran");
            // Each settle's last sample lies past its limit.
            assert!(
                micros
                    <= rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
                        + u64::from(rfpll::FREQUENCY_READY_SAMPLES)
                        + 1,
                "{code} {ready:?}: {micros} µs"
            );
            match (today.get().expect("ran"), new) {
                (Ok(RfpllFrequencyAction::Complete(_)), Ok(())) => {
                    assert_eq!(record, PhyRecord::Clean);
                }
                (
                    Ok(RfpllFrequencyAction::Failed(
                        RfpllFrequencyFailure::FrequencyReadyDeadlineExceeded { samples },
                    )),
                    Err(PhyFault::FrequencyReady),
                ) => {
                    assert_eq!(samples, rfpll::FREQUENCY_READY_SAMPLES);
                    assert_eq!(
                        record.last().map(|last| (last.site, last.transaction)),
                        Some((WaitSite::RxProgramFrequency, Transaction::FrequencyReady))
                    );
                }
                (today, new) => panic!("{code} {ready:?}: today {today:?}, new {new:?}"),
            }
        }
    }
}

#[test]
fn a_table_frequency_is_one_of_the_table_s_eighty_five() {
    assert_eq!(
        rfpll::TableFrequency::new(1).map(rfpll::TableFrequency::mhz),
        Some(2_412)
    );
    assert_eq!(
        rfpll::TableFrequency::new(14).map(rfpll::TableFrequency::mhz),
        Some(2_484)
    );
    assert_eq!(
        rfpll::TableFrequency::new(2_400).map(rfpll::TableFrequency::mhz),
        Some(2_400)
    );
    assert_eq!(rfpll::TableFrequency::new(2_399), None);
    assert_eq!(rfpll::TableFrequency::new(2_485), None);
    assert_eq!(rfpll::TableFrequency::new(5_180), None);
}

/// Today's D-code machine to its end, as the baseband's driver completes it.
fn today_dcode<A: Answers>(log: &mut JournalLog<A>) -> Result<PhyDcodeAction, Spent> {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, |hardware| {
        let mut transition = PhyDcodeTransition::new(PhyDcodeParameters {
            crystal_selector: 0,
        });
        loop {
            let action = transition.action();
            let completion = match PhyDcodeExternalBinding::lower(action) {
                Err(_) => return Ok(action),
                Ok(PhyDcodeExternalBinding::Rfpll(_)) => {
                    let PhyDcodeAction::Rfpll(action) = action else {
                        panic!("an RFPLL binding lowers an RFPLL action");
                    };
                    dcode::PhyDcodeCompletion::Rfpll(today_rfpll_edge(hardware, action)?)
                }
                Ok(PhyDcodeExternalBinding::I2c(binding)) => {
                    match run(crate::target_executor::complete_dcode_i2c(
                        binding,
                        hardware,
                        |_, _| core::future::ready(Ok(())),
                    )) {
                        Ok(completion) => completion,
                        Err(PhyTargetPortError::HardwareEdgeTimedOut) => return Err(Spent),
                        Err(error) => panic!("today's D-code edge: {error:?}"),
                    }
                }
            };
            transition
                .advance(completion)
                .expect("today's machine takes its own completion");
        }
    })
    .expect("each memory holds its block's window")
}

fn new_dcode<A: Answers>(
    log: &mut JournalLog<A>,
) -> (Result<PhyDcodeOutcome, PhyFault>, PhyRecord, u64) {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        dcode::dcode::<RomShortDelay, _>(&timer, hardware, &mut record, WaitSite::BasebandDcode)
    })
    .expect("each memory holds its block's window");
    (result, record, timer.micros.get())
}

/// The D-code bytes: each code read in its own six-bit field.
fn dcode_byte(address: Address) -> Option<u8> {
    Some(match address {
        address if address == analog_i2c::rfpll::internal_dcode_0::ADDRESS => 0b1110_1011,
        address if address == analog_i2c::rfpll::internal_dcode_1::ADDRESS => 0b0101_0110,
        _ => 0b1010_0101,
    })
}

#[test]
fn the_dcode_makes_today_s_accesses_and_ends_as_today() {
    let mut ends = Vec::new();
    let answers = ready_answers()
        .into_iter()
        .map(|ready| (ready, HostIdle::AtFirstRead))
        .chain(HostIdle::every_for(WINDOW).map(|idle| (FrequencyReady::After(2), idle)));
    for (ready, idle) in answers {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            FrequencyAnswers {
                ready,
                rest: HostAnswers::new(idle, dcode_byte),
            },
            |log| today.set(Some(today_dcode(log))),
            |log| new.set(Some(new_dcode(log))),
        );
        let (new, record, micros) = new.get().expect("ran");
        // Each settle's last sample lies past its limit: a table's ready
        // poll and its switch, and six windows, a channel.
        assert!(
            micros
                <= dcode::DCODE_BOUND.as_micros()
                    + 4 * (u64::from(rfpll::FREQUENCY_READY_SAMPLES) + 1 + 6),
            "{ready:?} {idle:?}: {micros} µs"
        );
        ends.push((new.map(|_| ()), HostEnd::of(&accesses).commands));
        let last = record.last().map(|last| (last.site, last.transaction));
        match (agreement, today.get().expect("ran"), new) {
            (Agreement::Same, Ok(PhyDcodeAction::Complete(today)), Ok(new)) => {
                assert_eq!(today, new);
                assert_eq!(last, None);
            }
            (
                Agreement::Same,
                Ok(PhyDcodeAction::Failed(PhyDcodeFailure::Rfpll {
                    failure: RfpllFrequencyFailure::FrequencyReadyDeadlineExceeded { .. },
                    ..
                })),
                Err(PhyFault::FrequencyReady),
            ) => {
                assert_eq!(
                    last,
                    Some((WaitSite::BasebandDcode, Transaction::FrequencyReady))
                );
            }
            (_, _, Err(PhyFault::AnalogBus)) => {
                assert!(matches!(
                    last,
                    Some((WaitSite::BasebandDcode, Transaction::AnalogBus(_)))
                ));
            }
            (agreement, today, new) => {
                panic!("{ready:?} {idle:?} {agreement:?}: today {today:?}, new {new:?}")
            }
        }
    }
    // Done; the frequency not ready; a fault at the first command and in it.
    assert!(ends.iter().any(|end| end.0.is_ok()), "{ends:?}");
    assert!(
        ends.contains(&(Err(PhyFault::FrequencyReady), 0)),
        "{ends:?}"
    );
    for commands in [0, 1] {
        assert!(
            ends.contains(&(Err(PhyFault::AnalogBus), commands)),
            "{ends:?}"
        );
    }
}

#[test]
fn the_dcode_reads_eight_six_bit_codes_two_a_channel() {
    let mut log = JournalLog::new(FrequencyAnswers {
        ready: FrequencyReady::After(0),
        rest: HostAnswers::new(HostIdle::AtFirstRead, dcode_byte),
    });
    let (result, record, _) = new_dcode(&mut log);
    let low = analog_i2c::rfpll::internal_dcode_0::INTERNAL_DCODE_0.extract(0b1110_1011);
    let high = analog_i2c::rfpll::internal_dcode_1::INTERNAL_DCODE_1.extract(0b0101_0110);
    assert!(low <= 0x3f && high <= 0x3f);
    assert_eq!(
        result,
        Ok(PhyDcodeOutcome {
            codes: [low, high, low, high, low, high, low, high]
        })
    );
    assert_eq!(record, PhyRecord::Clean);
}

const CHANNEL_INIT: PhyChannelFrequencyInitRequest = PhyChannelFrequencyInitRequest {
    frequency_register_mode:
        oer_chips_esp32s31_hal::types::FrequencyRegisterMode::ParameterOverride,
    frequency_table_initialized: false,
    crystal_selector: 1,
    middle_xtal_duty: 0x1b,
    outer_xtal_duty: 0x24,
    front_end_parameter_bit: true,
};

/// Today's channel-frequency machine to its end, as the cold prefix lowers
/// it: its terminal action.
fn today_channel_init<A: Answers>(
    log: &mut JournalLog<A>,
    request: PhyChannelFrequencyInitRequest,
) -> Result<PhyChannelFrequencyInitAction, Spent> {
    use oer_chips_esp32s31_hal::radio::phy::frequency as hal;
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, |hardware| {
        let mut transition = PhyChannelFrequencyInitTransition::new(request);
        loop {
            let action = transition.action();
            let completion = match action {
                PhyChannelFrequencyInitAction::Complete(_)
                | PhyChannelFrequencyInitAction::Failed(_) => return Ok(action),
                PhyChannelFrequencyInitAction::ConfigureFrequencyRegisters { mode } => {
                    hal::initialize_registers(hardware, mode);
                    PhyChannelFrequencyInitCompletion::FrequencyRegistersConfigured { mode }
                }
                PhyChannelFrequencyInitAction::WriteMasked { value } => {
                    counted_request(hardware, PhyColdI2cRequest::write_field(value))?;
                    PhyChannelFrequencyInitCompletion::MaskedWrite {
                        field: value.field(),
                    }
                }
                PhyChannelFrequencyInitAction::WriteByte { address, value } => {
                    counted_request(hardware, PhyColdI2cRequest::write_byte(address, value))?;
                    PhyChannelFrequencyInitCompletion::ByteWrite { address }
                }
                PhyChannelFrequencyInitAction::ReadByte { address } => {
                    let PhyColdI2cOutcome::Read { value, .. } =
                        counted_request(hardware, PhyColdI2cRequest::read_byte(address))?
                    else {
                        panic!("a read reads");
                    };
                    PhyChannelFrequencyInitCompletion::ByteRead { address, value }
                }
                PhyChannelFrequencyInitAction::Rfpll { action, .. } => {
                    PhyChannelFrequencyInitCompletion::Rfpll(today_rfpll_edge(hardware, action)?)
                }
                PhyChannelFrequencyInitAction::Table(PhyFrequencyTableAction::WriteMemory {
                    entry_index,
                    word_index,
                    address,
                    value,
                    mode,
                }) => {
                    hal::write_memory(hardware, address, value, mode);
                    PhyChannelFrequencyInitCompletion::Table(PhyFrequencyTableCompletion {
                        entry_index,
                        word_index,
                        address,
                    })
                }
                PhyChannelFrequencyInitAction::I2c(action) => {
                    PhyChannelFrequencyInitCompletion::I2c(today_frequency_i2c_edge(
                        hardware, action,
                    )?)
                }
                PhyChannelFrequencyInitAction::Table(PhyFrequencyTableAction::Complete(_)) => {
                    panic!("the parent moves on from its table's last write")
                }
            };
            transition
                .advance(completion)
                .expect("today's machine takes its own completion");
        }
    })
    .expect("each memory holds its block's window")
}

/// One edge of today's frequency I2C machine in the cold prefix.
fn today_frequency_i2c_edge(
    registers: &mut impl SharedPhyAccess,
    action: PhyFrequencyI2cAction,
) -> Result<PhyFrequencyI2cCompletion, Spent> {
    use oer_chips_esp32s31_hal::radio::phy::frequency as hal;
    Ok(match action {
        PhyFrequencyI2cAction::WriteMasked { value } => {
            counted_request(registers, PhyColdI2cRequest::write_field(value))?;
            PhyFrequencyI2cCompletion::MaskedWrite {
                field: value.field(),
            }
        }
        PhyFrequencyI2cAction::ReadByte { address } => {
            let PhyColdI2cOutcome::Read { value, .. } =
                counted_request(registers, PhyColdI2cRequest::read_byte(address))?
            else {
                panic!("a read reads");
            };
            PhyFrequencyI2cCompletion::ByteRead { address, value }
        }
        PhyFrequencyI2cAction::WriteMemory {
            descriptor_index,
            copy_index,
            address,
            value,
            mode,
        } => {
            hal::write_memory(registers, address, value, mode);
            PhyFrequencyI2cCompletion::MemoryWrite {
                descriptor_index,
                copy_index,
                address,
            }
        }
        PhyFrequencyI2cAction::ConfigureNumberAddresses(addresses) => {
            hal::configure_i2c_number_addresses(registers, addresses);
            PhyFrequencyI2cCompletion::NumberAddressesConfigured(addresses)
        }
        PhyFrequencyI2cAction::Complete(_) => panic!("the parent moves on from its last edge"),
    })
}

fn new_channel_init<A: Answers>(
    log: &mut JournalLog<A>,
    request: PhyChannelFrequencyInitRequest,
) -> (
    Result<PhyChannelFrequencyInitOutcome, PhyFault>,
    PhyRecord,
    u64,
) {
    let memories = RadioMemories::new(log, 0);
    let timer = Stepping::default();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(log, memories, |hardware| {
        frequency::channel_frequency_init::<RomShortDelay, _>(
            &timer,
            hardware,
            request,
            &mut record,
        )
    })
    .expect("each memory holds its block's window");
    (result, record, timer.micros.get())
}

fn channel_init_ends_as_today(
    agreement: Agreement,
    today: Result<PhyChannelFrequencyInitAction, Spent>,
    (new, record, micros): (
        Result<PhyChannelFrequencyInitOutcome, PhyFault>,
        PhyRecord,
        u64,
    ),
) {
    assert!(
        micros <= frequency::CHANNEL_FREQUENCY_INIT_BOUND.as_micros() + 512,
        "{micros} µs"
    );
    let last = record.last().map(|last| (last.site, last.transaction));
    match (agreement, today, new) {
        (Agreement::Same, Ok(PhyChannelFrequencyInitAction::Complete(today)), Ok(new)) => {
            assert_eq!(today, new);
            let unlocked = new.calibration.is_some_and(|calibration| {
                [calibration.nominal, calibration.low, calibration.high]
                    .iter()
                    .any(|run| !run.lock_observed)
            });
            assert_eq!(
                last,
                unlocked.then_some((WaitSite::ChannelFrequencyInit, Transaction::RfpllLock))
            );
        }
        (_, _, Err(PhyFault::AnalogBus)) => {
            assert!(matches!(
                last,
                Some((WaitSite::ChannelFrequencyInit, Transaction::AnalogBus(_)))
            ));
        }
        (agreement, today, new) => panic!("{agreement:?}: today {today:?}, new {new:?}"),
    }
}

#[test]
fn the_channel_frequency_makes_today_s_accesses_and_ends_as_today() {
    for initialized in [false, true] {
        let request = PhyChannelFrequencyInitRequest {
            frequency_table_initialized: initialized,
            ..CHANNEL_INIT
        };
        for synthesizer in [
            Synthesizer::SHORT,
            Synthesizer::new(Lock::Never, 0x0c8, 0, 0),
        ] {
            for idle in HostIdle::every_for(WINDOW) {
                let today = Cell::new(None);
                let new = Cell::new(None);
                let (agreement, _) = compare(
                    synthesizer.answers(idle),
                    |log| today.set(Some(today_channel_init(log, request))),
                    |log| new.set(Some(new_channel_init(log, request))),
                );
                channel_init_ends_as_today(
                    agreement,
                    today.get().expect("ran"),
                    new.get().expect("ran"),
                );
            }
        }
    }
}

#[test]
fn the_channel_frequency_stops_at_each_command_as_today() {
    let whole = {
        let mut log = JournalLog::new(Synthesizer::SHORT.answers(HostIdle::AtFirstRead));
        let (result, _, _) = new_channel_init(&mut log, CHANNEL_INIT);
        assert!(result.is_ok());
        HostEnd::of(&log.accesses()).commands
    };
    for command in 0..whole {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            Synthesizer::SHORT.stuck_from(command),
            |log| today.set(Some(today_channel_init(log, CHANNEL_INIT))),
            |log| new.set(Some(new_channel_init(log, CHANNEL_INIT))),
        );
        assert_eq!(agreement, Agreement::TodayWaitsLonger, "{command}");
        assert_eq!(today.get(), Some(Err(Spent)), "{command}");
        assert_eq!(
            HostEnd::of(&accesses),
            HostEnd {
                commands: command + 1,
                busy_at_last_read: Some(true)
            },
            "{command}"
        );
        channel_init_ends_as_today(agreement, Err(Spent), new.get().expect("ran"));
    }
}

#[test]
fn the_table_and_the_capacitor_memory_write_today_s_words() {
    use oer_chips_esp32s31_hal::radio::phy::frequency as hal;
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            crystal_selector: 1,
            middle_xtal_duty: 0x1b,
            outer_xtal_duty: 0x24,
            sdm_register_six_upper: 0b1010_1000,
        },
        low_frequency_cap: 0x0a0,
        high_frequency_cap: 0x1f0,
    };
    let answers = HostAnswers::new(HostIdle::AtFirstRead, |_| None);
    let today = Cell::new(None);
    let new = Cell::new(None);
    let (agreement, accesses) = compare(
        answers,
        |log| {
            let memories = RadioMemories::new(log, 0);
            with_hardware(log, memories, |hardware| {
                let mut transition = PhyFrequencyTableTransition::new(table);
                loop {
                    match transition.action() {
                        PhyFrequencyTableAction::Complete(outcome) => {
                            today.set(Some(outcome));
                            return;
                        }
                        PhyFrequencyTableAction::WriteMemory {
                            entry_index,
                            word_index,
                            address,
                            value,
                            mode,
                        } => {
                            hal::write_memory(hardware, address, value, mode);
                            transition
                                .advance(PhyFrequencyTableCompletion {
                                    entry_index,
                                    word_index,
                                    address,
                                })
                                .expect("today's machine takes its own completion");
                        }
                    }
                }
            })
            .expect("each memory holds its block's window");
        },
        |log| {
            let memories = RadioMemories::new(log, 0);
            new.set(Some(
                with_hardware(log, memories, |hardware| {
                    frequency::frequency_table(hardware, table)
                })
                .expect("each memory holds its block's window"),
            ));
        },
    );
    assert_eq!(agreement, Agreement::Same);
    assert_eq!(today.get(), new.get());
    assert!(!accesses.is_empty());

    for (fill, delta) in [(0x0000_0080, 5), (0x0000_0080, -300), (0x0000_01f0, 40)] {
        let request = PhyFrequencyCapMemoryRequest {
            correction: PhyFrequencyCapCorrection::from_delta(delta),
            current_channel: 6,
        };
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, _) = compare(
            HostAnswers::new(HostIdle::AtFirstRead, |_| None),
            |log| {
                let memories = RadioMemories::new(log, fill);
                today.set(Some(
                    with_hardware(log, memories, |hardware| {
                        today_cap_memory(hardware, request)
                    })
                    .expect("each memory holds its block's window"),
                ));
            },
            |log| {
                let memories = RadioMemories::new(log, fill);
                new.set(Some(
                    with_hardware(log, memories, |hardware| {
                        frequency::cap_memory(hardware, request)
                    })
                    .expect("each memory holds its block's window"),
                ));
            },
        );
        assert_eq!(agreement, Agreement::Same, "{fill:#x} {delta}");
        assert_eq!(today.get(), new.get(), "{fill:#x} {delta}");
    }
}

fn today_cap_memory(
    registers: &mut impl SharedPhyAccess,
    request: PhyFrequencyCapMemoryRequest,
) -> PhyFrequencyCapMemoryOutcome {
    let mut transition = PhyFrequencyCapMemoryTransition::new(request);
    loop {
        let action = transition.action();
        if let PhyFrequencyCapMemoryAction::Complete(outcome) = action {
            return outcome;
        }
        let completion = crate::target_port::rfpll::complete_memory(registers, action)
            .expect("today's memory edge lowers");
        transition
            .advance(completion)
            .expect("today's machine takes its own completion");
    }
}

/// The wake's stretch over `answers`, today and as the procedure: whether
/// each ended done, and where the new run left the hosts.
fn wake_stretch<A: Answers + Clone>(
    answers: A,
    today: impl FnOnce(
        &Stepping,
        &mut oer_chips_esp32s31_hal::radio::domain::PhyHardware<
            '_,
            oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<'_, A>,
        >,
    ) -> Result<(), PhyTargetPortError>,
    new: impl FnOnce(
        &Stepping,
        &mut oer_chips_esp32s31_hal::radio::domain::PhyHardware<
            '_,
            oer_chips_esp32s31_hal::radio::phy::registers::journal::JournalPlacement<'_, A>,
        >,
        &mut PhyRecord,
    ) -> Result<(), PhyFault>,
    site: WaitSite,
    bound: oer_portable_time::Duration,
) -> (Agreement, bool, bool, HostEnd) {
    let old = Cell::new(None);
    let done = Cell::new(None);
    let (agreement, accesses) = compare(
        answers,
        |log| {
            let memories = RadioMemories::new(log, 0);
            let timer = Stepping::default();
            old.set(Some(
                with_hardware(log, memories, |hardware| today(&timer, hardware))
                    .expect("each memory holds its block's window"),
            ));
        },
        |log| {
            let memories = RadioMemories::new(log, 0);
            let timer = Stepping::default();
            let mut record = PhyRecord::Clean;
            let result =
                with_hardware(log, memories, |hardware| new(&timer, hardware, &mut record))
                    .expect("each memory holds its block's window");
            // Each wait's last sample lies past its limit, a microsecond.
            let waits = bound.as_micros() / crate::executor::wait::poll::OBSERVATION_MICROS;
            assert!(
                timer.micros.get() <= bound.as_micros() + waits,
                "{} µs",
                timer.micros.get()
            );
            match result {
                Ok(()) => assert_eq!(record, PhyRecord::Clean),
                Err(fault) => {
                    assert_eq!(fault, PhyFault::AnalogBus);
                    assert!(matches!(
                        record.last().map(|last| (last.site, last.transaction)),
                        Some((recorded, Transaction::AnalogBus(_))) if recorded == site
                    ));
                }
            }
            done.set(Some(result.is_ok()));
        },
    );
    let old = old.get().expect("ran");
    assert!(
        matches!(old, Ok(()) | Err(PhyTargetPortError::HardwareEdgeTimedOut)),
        "{old:?}"
    );
    (
        agreement,
        old.is_ok(),
        done.get().expect("ran"),
        HostEnd::of(&accesses),
    )
}

/// The host answers at which the wake's two paths end apart. Today's
/// direct calls give each start and each completion its own window, and so
/// does the procedure, each wait its own settle: none is expected.
fn wake_differences<A: Answers + Clone>(
    answers: impl Fn(HostIdle) -> A,
    run: impl Fn(A) -> (Agreement, bool, bool, HostEnd),
) -> Vec<(HostIdle, bool, HostEnd)> {
    let mut apart = Vec::new();
    for idle in HostIdle::every_for(WINDOW) {
        let (agreement, today, new, end) = run(answers(idle));
        match (agreement, today == new) {
            (Agreement::Same, true) => {}
            (Agreement::TodayWaitsLonger, _) => {
                assert!(!new, "{idle:?}: the procedure ends at its fault");
                apart.push((idle, today, end));
            }
            (Agreement::Same, false) => panic!("{idle:?}: one journal, two endings"),
        }
    }
    apart
}

#[test]
fn the_wake_s_frequency_i2c_makes_today_s_accesses() {
    for bit in [false, true] {
        let apart = wake_differences(
            |idle| HostAnswers::new(idle, |_| Some(0b1010_0101)),
            |answers| {
                wake_stretch(
                    answers,
                    |timer, hardware| {
                        radio_lifecycle::publish_wake_frequency_i2c(timer, hardware, bit)
                    },
                    |timer, hardware, record| {
                        frequency::frequency_i2c(
                            timer,
                            hardware,
                            PhyFrequencyI2cRequest::retained_wake(bit),
                            record,
                            WaitSite::WakeFrequencyI2c,
                        )
                        .map(|_| ())
                    },
                    WaitSite::WakeFrequencyI2c,
                    frequency::FREQUENCY_I2C_BOUND,
                )
            },
        );
        assert_eq!(apart, Vec::new(), "{bit}");
    }
}

#[test]
fn the_wake_s_clock_generator_reset_makes_today_s_accesses() {
    let apart = wake_differences(
        |idle| HostAnswers::new(idle, |_| Some(0b1010_0101)),
        |answers| {
            wake_stretch(
                answers,
                |timer, hardware| {
                    crate::target_executor::reset_clock_generator_direct(timer, hardware)
                },
                |timer, hardware, record| {
                    dcode::reset_ckgen(timer, hardware, record, WaitSite::WakeClockGenerator)
                },
                WaitSite::WakeClockGenerator,
                dcode::RESET_CKGEN_BOUND,
            )
        },
    );
    assert_eq!(apart, Vec::new());
}

#[test]
fn the_dcode_ends_at_each_channel_s_frequency_as_today() {
    for channel in 0..4 {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            FrequencyAnswers {
                ready: FrequencyReady::StuckFrom(channel),
                rest: HostAnswers::new(HostIdle::AtFirstRead, dcode_byte),
            },
            |log| today.set(Some(today_dcode(log))),
            |log| new.set(Some(new_dcode(log))),
        );
        assert_eq!(agreement, Agreement::Same, "{channel}");
        let (new, record, _) = new.get().expect("ran");
        assert_eq!(new, Err(PhyFault::FrequencyReady), "{channel}");
        assert_eq!(
            record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::BasebandDcode, Transaction::FrequencyReady))
        );
        assert!(
            matches!(
                today.get(),
                Some(Ok(PhyDcodeAction::Failed(PhyDcodeFailure::Rfpll {
                    calibration_index,
                    failure: RfpllFrequencyFailure::FrequencyReadyDeadlineExceeded { .. },
                }))) if usize::from(calibration_index) == channel
            ),
            "{channel}: {:?}",
            today.get()
        );
        // The channels before it: the reset's four field writes and the two
        // reads, ten commands each.
        assert_eq!(HostEnd::of(&accesses).commands, channel * 10, "{channel}");
    }
}

#[test]
fn the_dcode_stops_at_each_command_as_today() {
    let ready = |rest| FrequencyAnswers {
        ready: FrequencyReady::After(0),
        rest,
    };
    let whole = {
        let mut log = JournalLog::new(ready(HostAnswers::new(HostIdle::AtFirstRead, dcode_byte)));
        assert!(new_dcode(&mut log).0.is_ok());
        HostEnd::of(&log.accesses()).commands
    };
    assert_eq!(whole, 40);
    for command in 0..whole {
        let today = Cell::new(None);
        let new = Cell::new(None);
        let (agreement, accesses) = compare(
            ready(HostAnswers::stuck_from(command, dcode_byte)),
            |log| today.set(Some(today_dcode(log))),
            |log| new.set(Some(new_dcode(log))),
        );
        assert_eq!(agreement, Agreement::TodayWaitsLonger, "{command}");
        assert_eq!(today.get(), Some(Err(Spent)), "{command}");
        let (new, record, _) = new.get().expect("ran");
        assert_eq!(new, Err(PhyFault::AnalogBus), "{command}");
        assert!(matches!(
            record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::BasebandDcode, Transaction::AnalogBus(_)))
        ));
        assert_eq!(
            HostEnd::of(&accesses),
            HostEnd {
                commands: command + 1,
                busy_at_last_read: Some(true)
            },
            "{command}"
        );
    }
}

#[test]
fn the_wake_s_frequency_i2c_stops_at_each_command_as_today() {
    for bit in [false, true] {
        // The snapshot's field write, two commands, and the three reads.
        for command in 0..5 {
            let (agreement, today, new, end) = wake_stretch(
                HostAnswers::stuck_from(command, |_| Some(0b1010_0101)),
                |timer, hardware| radio_lifecycle::publish_wake_frequency_i2c(timer, hardware, bit),
                |timer, hardware, record| {
                    frequency::frequency_i2c(
                        timer,
                        hardware,
                        PhyFrequencyI2cRequest::retained_wake(bit),
                        record,
                        WaitSite::WakeFrequencyI2c,
                    )
                    .map(|_| ())
                },
                WaitSite::WakeFrequencyI2c,
                frequency::FREQUENCY_I2C_BOUND,
            );
            // Both end at their fault, each command's waits their own.
            assert_eq!(
                (agreement, today, new),
                (Agreement::Same, false, false),
                "{bit} {command}"
            );
            assert_eq!(
                end,
                HostEnd {
                    commands: command + 1,
                    busy_at_last_read: Some(true)
                },
                "{bit} {command}"
            );
        }
    }
}
