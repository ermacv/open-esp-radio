//! The radio's life over the session of the tests: a stop from every position, every failure, and
//! behind each end a start that writes what the first one wrote.

use super::session::{Question, Went, apart};
use super::*;
use crate::hooked::running;
use crate::wifi::radio::Stands;
use oer_ip_espressif_wifi_mac_block::TxPowerTable;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::life::forge;
use oer_protocols_ieee80211_contracts_lower_mac::{ClosePoll, WakePoll};
use oer_protocols_ieee80211_contracts_lower_mac::{Station, ValueCommand};
use oer_protocols_ieee80211_wire::network_power::NetworkPower;
use suite::Harness as _;

/// How a run ends, or a start that makes none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndsBy {
    /// The stop of a run.
    Stop,
    /// The start fails at its level.
    FailedStart(StartFailure),
    /// A stop while a start waits, in this position.
    StopInStart(Waits),
    /// A stop behind a move that failed at its level.
    FailedMove(RetuneCause),
    /// A stop while a move waits for its channel.
    StopInMove,
    /// A stop in a sleep, in this position.
    StopInSleep(Sleeps),
}

/// Where a sleep is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Sleeps {
    /// RF's close is waited for.
    Closes,
    Asleep,
    /// This is waited for on the way back.
    Wakes(Question),
}

/// What a start waits for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Waits {
    Mac,
    Edge,
    Channel,
}

/// Each end that leaves the radio stopped with a next start.
const ENDS: [EndsBy; 15] = [
    EndsBy::Stop,
    EndsBy::FailedStart(StartFailure::Radio),
    EndsBy::FailedStart(StartFailure::Mac),
    EndsBy::FailedStart(StartFailure::Channel),
    EndsBy::StopInStart(Waits::Mac),
    EndsBy::StopInStart(Waits::Edge),
    EndsBy::StopInStart(Waits::Channel),
    EndsBy::FailedMove(RetuneCause::Mac),
    EndsBy::FailedMove(RetuneCause::Channel),
    EndsBy::StopInMove,
    EndsBy::FailedMove(RetuneCause::Rf),
    EndsBy::StopInSleep(Sleeps::Closes),
    EndsBy::StopInSleep(Sleeps::Asleep),
    EndsBy::StopInSleep(Sleeps::Wakes(Question::Rf)),
    EndsBy::StopInSleep(Sleeps::Wakes(Question::Channel)),
];

/// How the last chain before a move ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LastEnds {
    /// It was on the air, and the MAC completes it.
    OnAir,
    /// It waited for the air, and its queue's timeout came.
    TimedOut,
    /// It waited, and no edge came: the port looks by itself.
    Unsaid,
}

const NOW: Instant = Instant::EPOCH;

fn cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

/// The ceiling that the port's powers were made under.
fn ceiling<H: Dma>(port: &TestPort<'_, '_, H, StationModel>) -> i8 {
    let [first, ..] = TxPowerEntry::every();
    port.parts.powers.table().at(first).primary.get()
}

/// What a MAC's words take of the powers under the ceiling `now`, behind those under `last`.
fn power_writes(last: Option<i8>, now: i8) -> Vec<oer_portable_machine_model::Access> {
    let table = |ceiling| {
        let ceiling = QuarterDbm::new(ceiling);
        TxPowerTable::new(TxPowerEntry::every().map(|entry| Ceiling.pair(entry, ceiling)))
    };
    let (log, access) = apart();
    let mut mac = running(access);
    if let Some(last) = last {
        mac.set_powers(&table(last));
    }
    writes_of(log, || mac.set_powers(&table(now)))
}

/// The radio of a stand, with the rights that its life needs.
struct Life<'s, 'p, 'id, H: Dma> {
    stand: &'s mut Stand<'p, 'id, H, StationModel>,
    right: StopRight<'id>,
    stopped: Option<Stopped<'id>>,
}

impl<'s, 'p, 'id, H: Dma> Life<'s, 'p, 'id, H> {
    fn new(
        stand: &'s mut Stand<'p, 'id, H, StationModel>,
        rights: suite::Rights<'id, StationModel>,
    ) -> Self {
        Self {
            stand,
            right: rights.right,
            stopped: rights.stopped,
        }
    }

    fn begins(&mut self) -> Starting<'id> {
        let stopped = self.stopped.take().expect("the radio is stopped");
        self.stand.port.start(stopped, channel(), NOW)
    }

    fn polls(
        &mut self,
        starting: Starting<'id>,
        now: Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>> {
        self.stand.port.poll_start(starting, &mut cx(), now)
    }

    /// A start to its run.
    fn runs(&mut self) -> Running<'id> {
        let starting = self.begins();
        let Ok(StartPoll::Running(running)) = self.polls(starting, NOW) else {
            panic!("the start runs the radio");
        };
        running
    }

    /// A stop that nothing holds back.
    fn stops(&mut self, from: StopFrom<'id>) {
        let stopping = self.stand.port.stop(&mut self.right, from);
        let StopPoll::Stopped(stopped) = self.stand.port.poll_stop(stopping, &mut cx(), NOW) else {
            panic!("the stop ends");
        };
        self.stopped = Some(stopped);
    }

    /// A stop asked while `question` is not answered: it waits for the answer, then ends.
    fn stops_behind(&mut self, from: StopFrom<'id>, question: Question) {
        let stopping = self.stand.port.stop(&mut self.right, from);
        let StopPoll::Pending(stopping) = self.stand.port.poll_stop(stopping, &mut cx(), NOW)
        else {
            panic!("the answer to {question:?} is waited for");
        };
        self.answers();
        let StopPoll::Stopped(stopped) = self.stand.port.poll_stop(stopping, &mut cx(), NOW) else {
            panic!("the stop ends behind the answer to {question:?}");
        };
        self.stopped = Some(stopped);
    }

    /// The session answers from now on.
    fn answers(&self) {
        self.stand.session.holds.set(None);
        self.stand.session.answers();
    }

    /// A start that fails.
    fn fails(&mut self) -> StartFailure {
        let mut starting = self.begins();
        let mut now = NOW;
        loop {
            match self.polls(starting, now) {
                Ok(StartPoll::Running(..)) => panic!("the start fails"),
                // Only the ready edge is waited for, by the port's own deadline.
                Ok(StartPoll::Pending(again)) => {
                    starting = again;
                    now = self
                        .stand
                        .port
                        .deadline()
                        .expect("the port waits by the clock");
                }
                Err(StartFailed { stopped, cause }) => {
                    self.stopped = Some(stopped);
                    return cause;
                }
            }
        }
    }

    /// Whether the port says that a chain ended.
    fn sent(&mut self) -> Signal {
        self.stand.port.poll_facts(&mut cx(), NOW).tx
    }

    /// One life of the radio that ends by `end`.
    fn ends_by(&mut self, end: EndsBy) {
        let session = Rc::clone(&self.stand.session);
        match end {
            EndsBy::Stop => {
                let running = self.runs();
                self.stops(StopFrom::Running(running));
            }
            EndsBy::FailedStart(at) => {
                match at {
                    StartFailure::Radio => session.refuses.set(true),
                    StartFailure::Mac => session.edge(false),
                    StartFailure::Channel => session.detuned.set(true),
                }
                assert_eq!(self.fails(), at, "the level that failed is named");
                session.edge(true);
            }
            EndsBy::StopInStart(waits) => {
                match waits {
                    Waits::Mac => session.holds.set(Some(Question::Mac)),
                    Waits::Edge => session.edge(false),
                    Waits::Channel => session.holds.set(Some(Question::Channel)),
                }
                let starting = self.begins();
                let Ok(StartPoll::Pending(starting)) = self.polls(starting, NOW) else {
                    panic!("the start waits for {waits:?}");
                };
                let from = StopFrom::Starting(starting);
                match waits {
                    Waits::Mac => self.stops_behind(from, Question::Mac),
                    Waits::Channel => self.stops_behind(from, Question::Channel),
                    // Its MAC is given up at once.
                    Waits::Edge => self.stops(from),
                }
                session.edge(true);
            }
            EndsBy::FailedMove(RetuneCause::Rf) => {
                let running = self.runs();
                session.stuck.set(true);
                let port = &mut self.stand.port;
                let closing = port.sleep(running, NOW);
                let Err(RetuneFailure { failed, cause }) = port.poll_sleep(closing, &mut cx(), NOW)
                else {
                    panic!("the close fails");
                };
                assert_eq!(cause, RetuneCause::Rf);
                self.stops(StopFrom::RetuneFailed(failed));
            }
            EndsBy::StopInSleep(at) => {
                let running = self.runs();
                let port = &mut self.stand.port;
                let closing = port.sleep(running, NOW);
                if at == Sleeps::Closes {
                    session.holds.set(Some(Question::Rf));
                }
                match (port.poll_sleep(closing, &mut cx(), NOW), at) {
                    (Ok(ClosePoll::Pending(closing)), Sleeps::Closes) => {
                        self.stops_behind(StopFrom::Closing(closing), Question::Rf);
                    }
                    (Ok(ClosePoll::Asleep(asleep)), Sleeps::Asleep) => {
                        self.stops(StopFrom::Asleep(asleep));
                    }
                    (Ok(ClosePoll::Asleep(asleep)), Sleeps::Wakes(question)) => {
                        session.holds.set(Some(question));
                        let waking = port.wake(asleep, NOW);
                        let Ok(WakePoll::Pending(waking)) = port.poll_wake(waking, &mut cx(), NOW)
                        else {
                            panic!("the waking waits for {question:?}");
                        };
                        self.stops_behind(StopFrom::Waking(waking), question);
                    }
                    (other, _) => panic!("{at:?}: {other:?}"),
                }
            }
            EndsBy::FailedMove(at) => {
                let running = self.runs();
                match at {
                    RetuneCause::Mac => session.stays_busy(),
                    RetuneCause::Channel | RetuneCause::Rf => session.detuned.set(true),
                }
                let port = &mut self.stand.port;
                let retuning = port.retune(running, numbered(1), NOW);
                let Err(RetuneFailure { failed, cause }) =
                    port.poll_retune(retuning, &mut cx(), NOW)
                else {
                    panic!("the move fails at {at:?}");
                };
                assert_eq!(cause, at, "the level that failed is named");
                assert_eq!(
                    port.channel(),
                    channel().channel(),
                    "the channel it did not reach is not the port's"
                );
                assert_eq!(ceiling(port), 100, "nor are its powers");
                self.stops(StopFrom::RetuneFailed(failed));
            }
            EndsBy::StopInMove => {
                let running = self.runs();
                session.holds.set(Some(Question::Channel));
                let port = &mut self.stand.port;
                let retuning = port.retune(running, numbered(1), NOW);
                let Ok(RetunePoll::Pending(retuning)) = port.poll_retune(retuning, &mut cx(), NOW)
                else {
                    panic!("the move waits for its channel");
                };
                self.stops_behind(StopFrom::Retuning(retuning), Question::Channel);
            }
        }
    }

    /// The port holds what it held before its first start.
    #[track_caller]
    fn rests_whole(&self, behind: EndsBy) {
        let port = &self.stand.port;
        let Radio::Rests(rest) = &port.parts.radio else {
            panic!("{behind:?} leaves the radio at rest");
        };
        assert_eq!(
            rest.parts.ring.ring.parts.ring.len(),
            RING,
            "{behind:?}: every buffer of the ring"
        );
        assert_eq!(
            rest.parts.at.spares.resting(),
            STAGING + 1,
            "{behind:?}: every spare"
        );
        assert!(port.tx.book.home().is_ok(), "{behind:?}: every room");
        let lines = self.stand.lines.borrow();
        let of = |store| lines.iter().filter(|line| line.0 == store).count();
        assert_eq!(
            of(LineStore::Opened),
            of(LineStore::Closed),
            "{behind:?}: the handler's line is closed"
        );
    }
}

/// What a run's start wrote, and what its stop: the journal of a run from its MAC's lending.
fn a_run<H: Dma>(life: &mut Life<'_, '_, '_, H>) -> (Writes, Writes) {
    let session = Rc::clone(&life.stand.session);
    let log = session.log();
    let writes = |from: usize| -> Writes {
        let made = log.accesses().split_off(from);
        made.into_iter()
            .filter(|access| access.direction == Direction::Write)
            .collect()
    };
    let running = life.runs();
    let started = log.accesses().len();
    life.stops(StopFrom::Running(running));
    let all = writes(0);
    let stop = writes(started);
    (all[..all.len() - stop.len()].to_vec(), stop)
}

cases! {
    // The first run is of a port that never ran; each other's is behind another end.
    a_start_behind_each_end_is_as_the_first: StationModel, "wifi_life_ends", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let first = a_run(&mut life);
        assert!(!first.0.is_empty() && !first.1.is_empty());
        for end in ENDS {
            life.ends_by(end);
            life.rests_whole(end);
            assert_eq!(a_run(&mut life), first, "the run behind {end:?}");
        }
    };
    // Every two ends behind each other: what one leaves is not mended by the run between.
    an_end_behind_each_other_leaves_the_same: StationModel, "wifi_life_pairs", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let first = a_run(&mut life);
        for end in ENDS {
            for next in ENDS {
                life.ends_by(end);
                life.ends_by(next);
                life.rests_whole(next);
            }
            assert_eq!(a_run(&mut life), first, "the run behind {end:?} and another");
        }
    };
    a_stop_waits_in_each_of_its_positions: StationModel, "wifi_life_stop", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let first = a_run(&mut life);
        for question in [Question::Reset, Question::Home] {
            let running = life.runs();
            life.stand.session.holds.set(Some(question));
            life.stops_behind(StopFrom::Running(running), question);
            life.rests_whole(EndsBy::Stop);
            assert_eq!(a_run(&mut life), first, "the run behind {question:?}");
        }
        // The handler's line closes as the stop is asked.
        let running = life.runs();
        let stopping = life.stand.port.stop(&mut life.right, StopFrom::Running(running));
        assert_eq!(life.stand.lines.borrow().last().map(|line| line.0), Some(LineStore::Closed));
        let StopPoll::Stopped(stopped) = life.stand.port.poll_stop(stopping, &mut cx(), NOW)
        else {
            panic!("nothing is waited for");
        };
        life.stopped = Some(stopped);
        life.rests_whole(EndsBy::Stop);
    };
    // A start that fails at the MAC alone says so to the session, which ends the registration.
    the_mac_comes_home_with_how_its_run_ended: StationModel, "wifi_life_home", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        for end in ENDS {
            life.stand.session.went.borrow_mut().clear();
            life.ends_by(end);
            let went: &[Went] = match end {
                // It never came.
                EndsBy::FailedStart(StartFailure::Radio) => &[],
                EndsBy::FailedStart(StartFailure::Mac) => &[Went::NotReady],
                _ => &[Went::Ended],
            };
            assert_eq!(life.stand.session.went.borrow().as_slice(), went, "{end:?}");
        }
    };
    // Its next look is the port's deadline, 10 us behind the last; the last is at the bound.
    the_ready_edge_is_looked_at_by_the_ports_deadline: StationModel, "wifi_life_edge",
        |stand, rights| {
            let mut life = Life::new(&mut stand, rights);
            assert_eq!(life.stand.port.deadline(), None);
            life.stand.session.edge(false);
            let mut starting = life.begins();
            let mut now = NOW;
            for look in 1_u64..=100 {
                let Ok(StartPoll::Pending(again)) = life.polls(starting, now) else {
                    panic!("the edge did not come");
                };
                starting = again;
                now = life.stand.port.deadline().expect("the next look");
                assert_eq!(now, NOW.checked_add(Duration::from_micros(10 * look)).unwrap());
            }
            assert_eq!(now, NOW.checked_add(READY_WITHIN).unwrap());
            assert!(matches!(
                life.polls(starting, now),
                Err(StartFailed { cause: StartFailure::Mac, .. })
            ));
            assert_eq!(life.stand.port.deadline(), None);
        };
    // The powers of the tuned channel are the MAC's once, before its core opens and it runs.
    a_start_writes_the_channels_powers_once: StationModel, "wifi_life_powers", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        life.stand.session.cap.set(Some(QuarterDbm::new(0x30)));
        let running = life.runs();
        assert_eq!(ceiling(&life.stand.port), 0x30);
        let made = power_writes(None, 0x30);
        let place = |access: &oer_portable_machine_model::Access| access.place();
        let mut places: Vec<_> = made.iter().map(place).collect();
        places.dedup();
        let writes: Vec<_> = life.stand.session.log().accesses()
            .into_iter()
            .filter(|access| access.direction == Direction::Write)
            .collect();
        let of_powers: Vec<_> = writes
            .iter()
            .filter(|access| places.contains(&place(access)))
            .copied()
            .collect();
        assert_eq!(of_powers, made);
        life.stops(StopFrom::Running(running));
        life.rests_whole(EndsBy::Stop);
    };
    // The MAC that runs takes what its network lets the station send at, at once and as the chains do. Without a run nothing is
    // written, and the next run begins without it.
    the_networks_power_is_written_as_the_mac_runs: StationModel, "wifi_life_network_power", |stand, rights| {
        let most = |dbm| ValueCommand::SetPower(NetworkPower::AtMost(Dbm::new(dbm)));
        let mut life = Life::new(&mut stand, rights);
        let running = life.runs();
        assert_eq!(ceiling(&life.stand.port), 100);
        let log = life.stand.session.log();
        let writes = writes_of(log, || life.stand.port.set_values(most(14)));
        assert_eq!(writes, power_writes(Some(100), 11 * 4));
        assert_eq!(ceiling(&life.stand.port), 11 * 4);
        life.stops(StopFrom::Running(running));
        life.stand.port.set_values(most(10));
        let running = life.runs();
        assert_eq!(ceiling(&life.stand.port), 100);
        life.stops(StopFrom::Running(running));
        life.rests_whole(EndsBy::Stop);
    };
    // The PHY tunes over a quiet MAC, which runs again behind the answer.
    a_move_tunes_over_a_quiet_mac: StationModel, "wifi_life_move", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let running = life.runs();
        let log = life.stand.session.log();
        let control = |port: &TestPort<'_, '_, _, _>| match &port.parts.radio {
            Radio::Runs(_, Stands::Moving(..)) => "moving",
            Radio::Runs(..) => "runs",
            _ => "other",
        };
        life.stand.session.holds.set(Some(Question::Channel));
        life.stand.session.cap.set(Some(QuarterDbm::new(0x30)));
        assert_eq!(ceiling(&life.stand.port), 100, "the chip's most, 25 dBm");
        let before = log.accesses().len();
        let retuning = life.stand.port.retune(running, numbered(1), NOW);
        let Ok(RetunePoll::Pending(retuning)) =
            life.stand.port.poll_retune(retuning, &mut cx(), NOW)
        else {
            panic!("the channel is waited for");
        };
        assert!(log.accesses().len() > before, "the MAC was asked to stop");
        assert_eq!(control(&life.stand.port), "moving");
        assert_eq!(
            life.stand.port.channel(),
            channel().channel(),
            "not there yet"
        );
        assert_eq!(ceiling(&life.stand.port), 100, "nor its powers");
        let quiet = log.accesses().len();
        life.answers();
        assert_eq!(log.accesses().len(), quiet, "nothing is written while the PHY tunes");
        let Ok(RetunePoll::Running(running)) =
            life.stand.port.poll_retune(retuning, &mut cx(), NOW)
        else {
            panic!("the move ends");
        };
        assert_eq!(control(&life.stand.port), "runs");
        assert!(log.accesses().len() > quiet, "the MAC runs again");
        assert_eq!(life.stand.port.channel(), numbered(1).channel());
        assert_eq!(ceiling(&life.stand.port), 0x30, "the new channel's powers");
        let made = power_writes(Some(100), 0x30);
        let writes: Vec<_> = log.accesses()[quiet..]
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .copied()
            .collect();
        assert_eq!(writes[..made.len()], made, "before the MAC is let go");
        assert!(writes.len() > made.len());
        life.stops(StopFrom::Running(running));
        life.rests_whole(EndsBy::Stop);
    };
    // A move behind a chain that is out leaves the MAC alone until it has its end, whichever that is:
    // the port says the fact, or names the instant at which it does.
    a_move_waits_for_the_last_chain: StationModel, "wifi_life_behind", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        for end in [LastEnds::OnAir, LastEnds::TimedOut, LastEnds::Unsaid] {
            let running = life.runs();
            let log = life.stand.session.log();
            match end {
                LastEnds::OnAir => life.stand.hold_air(),
                LastEnds::TimedOut | LastEnds::Unsaid => life.stand.hold_medium(),
            }
            life.stand.send::<Station>(WmmAccessCategory::BestEffort);
            let before = log.accesses().len();
            let mut retuning = life.stand.port.retune(running, numbered(1), NOW);
            for _ in 0..2 {
                let Ok(RetunePoll::Pending(again)) =
                    life.stand.port.poll_retune(retuning, &mut cx(), NOW)
                else {
                    panic!("{end:?}: the chain is waited for");
                };
                retuning = again;
            }
            assert_eq!(log.accesses().len(), before, "{end:?}: the MAC is let alone");
            assert_eq!(life.sent(), Signal::Quiet, "{end:?}");
            match end {
                LastEnds::OnAir => {}
                LastEnds::TimedOut => {
                    let queue = CONTENDER_QUEUES.categories.at(WmmAccessCategory::BestEffort);
                    let queue =
                        queue.read(&oer_ip_espressif_wifi_mac_block::MacTxQueueIndex::ALL);
                    life.stand.queues().time_out(queue);
                }
                LastEnds::Unsaid => {
                    let due = life.stand.port.deadline().expect("the chain has a bound");
                    life.stand.clock.advance_to(due);
                }
            }
            life.stand.release_air();
            if end == LastEnds::OnAir {
                life.stand.air();
            }
            assert_eq!(life.sent(), Signal::Raised, "{end:?}: the port says that it ended");
            assert!(life.stand.settle().is_some(), "{end:?}");
            let Ok(RetunePoll::Running(running)) =
                life.stand.port.poll_retune(retuning, &mut cx(), NOW)
            else {
                panic!("{end:?}: the move goes on behind it");
            };
            assert_eq!(life.stand.port.channel(), numbered(1).channel());
            life.stops(StopFrom::Running(running));
            life.rests_whole(EndsBy::Stop);
        }
    };
    // The hardware keeps a chain on the air past the longest exchange: nothing ends it before the
    // MAC's reset, so the move does not wait for it, and the port asks for the stop.
    a_move_ends_where_its_chain_does_not: StationModel, "wifi_life_never", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let running = life.runs();
        life.stand.hold_air();
        life.stand.send::<Station>(WmmAccessCategory::BestEffort);
        let mut retuning = life.stand.port.retune(running, numbered(1), NOW);
        let mut looks = 0;
        let failed = loop {
            match life.stand.port.poll_retune(retuning, &mut cx(), NOW) {
                Ok(RetunePoll::Pending(again)) => retuning = again,
                Ok(RetunePoll::Running(_)) => panic!("its chain is out"),
                Err(RetuneFailure { failed, cause }) => {
                    assert_eq!(cause, RetuneCause::Mac);
                    break failed;
                }
            }
            looks += 1;
            assert!(looks < 4, "the wait ends");
            let due = life.stand.port.deadline().expect("the chain has a bound");
            life.stand.clock.advance_to(due);
            assert_eq!(life.sent(), Signal::Raised);
            assert_eq!(life.stand.settle(), None, "it has no end");
        };
        assert_eq!(looks, 2, "its lifetime, then the longest exchange");
        let facts = life.stand.port.poll_facts(&mut cx(), NOW);
        assert_eq!(facts.needs_stop, Signal::Raised);
        life.stops(StopFrom::RetuneFailed(failed));
        assert!(life.stand.settle().is_some(), "the reset ended it");
        life.rests_whole(EndsBy::Stop);
    };
    // No wrong pair can be written by who holds the machine's rights. Made here by force, each has an
    // answer that is true of the radio it finds, and none waits for nobody.
    a_right_out_of_its_place_has_its_end: StationModel, "wifi_life_forged", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let (key, stopped, _) = forge();
        // At rest: a start did not come up, a move has no radio, a stop is done.
        let polled = life.polls(key.start(stopped), NOW);
        assert!(matches!(polled, Err(StartFailed { cause: StartFailure::Radio, .. })));
        let (_, stopped, _) = forge();
        let retuning = key.retune(key.started(key.start(stopped)));
        let polled = life.stand.port.poll_retune(retuning, &mut cx(), NOW);
        assert!(matches!(polled, Err(RetuneFailure { cause: RetuneCause::Mac, .. })));
        let (_, stopped, _) = forge();
        let stopping = key.stop(StopFrom::Starting(key.start(stopped)));
        let polled = life.stand.port.poll_stop(stopping, &mut cx(), NOW);
        assert!(matches!(polled, StopPoll::Stopped(_)));
        life.rests_whole(EndsBy::Stop);
        // It runs: a start has what it wants, a move that nobody began failed, a stop goes down.
        let running = life.runs();
        let (_, stopped, _) = forge();
        assert!(matches!(life.polls(key.start(stopped), NOW), Ok(StartPoll::Running(_))));
        let polled = life.stand.port.poll_retune(key.retune(running), &mut cx(), NOW);
        assert!(matches!(polled, Err(RetuneFailure { cause: RetuneCause::Mac, .. })));
        let (_, stopped, _) = forge();
        let stopping = key.stop(StopFrom::Starting(key.start(stopped)));
        let StopPoll::Stopped(stopped) = life.stand.port.poll_stop(stopping, &mut cx(), NOW) else {
            panic!("a stop brings it to rest");
        };
        life.stopped = Some(stopped);
        life.rests_whole(EndsBy::Stop);
        // On its way down: a start waits for the way's end, and did not come up.
        let running = life.runs();
        life.stand.session.holds.set(Some(Question::Reset));
        let _stopping = life.stand.port.stop(&mut life.right, StopFrom::Running(running));
        let (_, stopped, _) = forge();
        let Ok(StartPoll::Pending(starting)) = life.polls(key.start(stopped), NOW) else {
            panic!("the reset is waited for");
        };
        life.answers();
        let polled = life.polls(starting, NOW);
        assert!(matches!(polled, Err(StartFailed { cause: StartFailure::Radio, .. })));
        life.rests_whole(EndsBy::Stop);
    };
    // The session's future is dropped with a question of the port's. A start and a move end by it; the MAC
    // stays the port's, which asks for its reset and for its home again. The next run is as the first.
    a_question_let_go_is_never_waited_for: StationModel, "wifi_life_let_go", |stand, rights| {
        let mut life = Life::new(&mut stand, rights);
        let session = Rc::clone(&life.stand.session);
        for (question, named) in [
            (Question::Mac, StartFailure::Radio),
            (Question::Channel, StartFailure::Channel),
        ] {
            session.lets_go.set(Some(question));
            assert_eq!(life.fails(), named, "{question:?}");
            life.rests_whole(EndsBy::FailedStart(named));
        }
        let running = life.runs();
        session.lets_go.set(Some(Question::Channel));
        let port = &mut life.stand.port;
        let retuning = port.retune(running, numbered(1), NOW);
        let Err(RetuneFailure { failed, cause }) = port.poll_retune(retuning, &mut cx(), NOW)
        else {
            panic!("nobody tunes");
        };
        assert_eq!(cause, RetuneCause::Channel);
        life.stops(StopFrom::RetuneFailed(failed));
        for question in [Question::Reset, Question::Home] {
            let running = life.runs();
            let came_home = session.went.borrow().len();
            session.lets_go.set(Some(question));
            life.stops(StopFrom::Running(running));
            assert_eq!(session.lets_go.get(), None, "{question:?} was let go");
            assert_eq!(session.went.borrow().len(), came_home + 1);
            life.rests_whole(EndsBy::Stop);
        }
        let running = life.runs();
        life.stops(StopFrom::Running(running));
    };
}
