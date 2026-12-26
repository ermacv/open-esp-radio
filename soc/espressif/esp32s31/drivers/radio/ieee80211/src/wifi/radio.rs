//! The radio's life in the port: one sum of the positions between a stopped radio and a running
//! one, moved by the polls of a start, a retune and a stop.
//!
//! | Position | Waits for |
//! |---|---|
//! | [`Radio::Rests`] | |
//! | [`Radio::Asked`] | the MAC, its block reset |
//! | [`Radio::Preparing`] | the MAC's ready edge, looked at by the clock ([`Preparing`]) |
//! | [`Radio::Tuning`] | the first channel |
//! | [`Radio::Runs`] | |
//! | [`Radio::Moving`] | the new channel, the MAC quiet |
//! | [`Radio::Unmoved`] | the stop, alone |
//! | [`Radio::Leaving`] | the channel of the move that the stop interrupted |
//! | [`Radio::Ending`] | the end of the ring's service |
//! | [`Radio::Resetting`] | the MAC at its reset |
//! | [`Radio::Homing`] | the session's word that the MAC is home |
//!
//! A position holds what exists in it. Its way is written once ([`Port::advance`]) for a start and
//! for a stop: what a stop does differently of a start's position is to give the MAC up. So behind
//! every end the port holds what it held before its first start, and the next start is as that one.
//!
//! **What waits, waits by the port's line or by the clock.** The session's answers and the end of
//! the ring's service pend the port's task. The next look at the ready edge is the port's deadline
//! ([`PortWake::deadline`]): whoever polls a start polls it then.

use core::task::{Context, Poll};

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    LiveRunning, RadioPort, Released, Retired, RetuneCause, RetuneFailure, RetunePoll, Retuning,
    RoomsHome, Running, StartFailed, StartFailure, StartPoll, Starting, StopFrom, StopPoll,
    StopRight, Stopped, Stopping, SupportedChannel, UnitsHome,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{HaltedMac, PreparedMac, ResetMac};

use super::{Port, PortTypes, ReceiveSide, TransmitSide};
use crate::{
    ClosedLine, KeeperOutcome, KeeperRecord, KeeperRing, MacSeen, OpenLine, PublishedRing,
    life::Down,
    link::{Home, NeedsMac, TuneFailed},
    run::{MacRun, Run, RunUp},
    server::{Ended, Ending},
    start::{Looked, Preparing},
    writes::LinkWrites,
};

/// What a stopped radio's port holds for its next start.
pub struct RestParts<C: PortTypes, W: ReceiveSide> {
    /// The ring at rest.
    pub ring: <W::Ring as PublishedRing>::Rest,
    /// The ring's server at rest.
    pub at: W::Resting,
    /// The line of the MAC's handler, closed.
    pub line: C::Line,
}

/// A run: the MAC open, the ring served.
pub(super) struct Runs<C: PortTypes, W: ReceiveSide> {
    /// The handler's line, open but behind an entry that closed it. It goes first where a run is let
    /// go.
    pub(super) line: <C::Line as ClosedLine>::Open,
    pub(super) mac: MacRun<C::Mac>,
    pub(super) served: W::Serving,
}

/// Where the radio is ([the module](self)).
pub(super) enum Radio<C: PortTypes, W: ReceiveSide> {
    Rests(RestParts<C, W>),
    Asked(RestParts<C, W>),
    Preparing {
        rest: RestParts<C, W>,
        mac: Preparing<C::Mac>,
    },
    Tuning {
        rest: RestParts<C, W>,
        mac: PreparedMac<C::Mac>,
    },
    Runs(Runs<C, W>),
    /// To the channel that it was asked, the port's once it is confirmed, with the powers there.
    Moving(Runs<C, W>, SupportedChannel<C::Caps>),
    Unmoved(Runs<C, W>, RetuneCause),
    Leaving {
        line: C::Line,
        mac: MacRun<C::Mac>,
        served: W::Serving,
    },
    Ending {
        line: C::Line,
        mac: MacRun<C::Mac>,
        stops: W::Stops,
    },
    Resetting {
        ring: Behind<W::Ring>,
        at: W::Resting,
        line: C::Line,
        why: Why,
    },
    Homing {
        rest: RestParts<C, W>,
        down: Down,
        why: Why,
    },
    /// A call of the port has it. A poll gives the position away through `&mut self` and puts the
    /// next one in its place before it returns, so nobody else sees this one.
    Taken,
}

/// The ring, as the MAC goes to its reset.
pub(super) enum Behind<R: PublishedRing> {
    /// It was not published.
    Rest(R::Rest),
    /// It is released over the reset.
    Published(R),
}

/// Why the radio goes down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Why {
    /// It was asked to stop.
    Stop,
    /// Its start failed at this level.
    Failed(StartFailure),
}

/// What a poll wants of a position on the way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Goal {
    Run,
    Stop,
}

/// What a way came to.
enum Came {
    Runs,
    Down(Down, Why),
}

/// What was served in the last run that ended, and how its service ended: a record, by which nothing
/// is decided. Before the first it says that nothing was.
pub struct LastRun<R: KeeperRing> {
    /// What was served.
    pub record: KeeperRecord,
    /// How the service ended.
    pub outcome: KeeperOutcome<R::Control>,
}

impl<R: KeeperRing> LastRun<R> {
    pub(super) fn before_any() -> Self {
        Self {
            record: KeeperRecord::default(),
            outcome: KeeperOutcome::Stopped,
        }
    }
}

impl<C: PortTypes, W: ReceiveSide> Radio<C, W> {
    /// The run, while the MAC is open and no stop was asked.
    pub(super) const fn runs(&mut self) -> Option<&mut Runs<C, W>> {
        match self {
            Self::Runs(runs) | Self::Moving(runs, _) | Self::Unmoved(runs, _) => Some(runs),
            _ => None,
        }
    }

    /// [`Self::runs`], to read.
    pub(super) const fn run(&self) -> Option<&Runs<C, W>> {
        match self {
            Self::Runs(runs) | Self::Moving(runs, _) | Self::Unmoved(runs, _) => Some(runs),
            _ => None,
        }
    }

    /// The instant of the next look at the MAC's ready edge.
    pub(super) const fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Preparing { mac, .. } => Some(mac.next()),
            _ => None,
        }
    }
}

impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide<Ring: PublishedRing<Mac = C::Mac>>>
    Port<'_, 'id, C, T, W>
{
    fn take(&mut self) -> Radio<C, W> {
        core::mem::replace(&mut self.parts.radio, Radio::Taken)
    }

    /// Move the radio on towards `goal`, as far as it goes now.
    fn advance(&mut self, goal: Goal, cx: &mut Context<'_>, now: Instant) -> Poll<Came> {
        loop {
            self.parts.radio = match (self.take(), goal) {
                (Radio::Asked(rest), _) => match self.parts.asks.mac.poll(cx) {
                    Poll::Pending => {
                        self.parts.radio = Radio::Asked(rest);
                        return Poll::Pending;
                    }
                    Poll::Ready(Err(none)) => {
                        self.parts.radio = Radio::Rests(rest);
                        let down = Down::no_mac(none);
                        return Poll::Ready(Came::Down(down, Why::Failed(StartFailure::Radio)));
                    }
                    Poll::Ready(Ok(mac)) => match goal {
                        Goal::Run => self.prepares(rest, mac, now),
                        // Nothing was asked of it: it goes home as it came.
                        Goal::Stop => {
                            let down = Down::by_reset(&mac);
                            self.parts.asks.home.ask(Home::Ended(mac.into()));
                            let why = Why::Stop;
                            Radio::Homing { rest, down, why }
                        }
                    },
                },
                (Radio::Preparing { rest, mac }, Goal::Stop) => {
                    self.given_up(rest, mac.give_up(), Why::Stop)
                }
                (Radio::Preparing { mut rest, mac }, Goal::Run) => match mac.look(now) {
                    Looked::Later(mac) => {
                        self.parts.radio = Radio::Preparing { rest, mac };
                        return Poll::Pending;
                    }
                    Looked::Never(mac) => self.given_up(rest, mac, Why::Failed(StartFailure::Mac)),
                    Looked::Ready(ready) => {
                        let walker = W::Ring::walker(&mut rest.ring);
                        let mac = ready.configure(
                            walker,
                            &mut self.parts.cold.platform,
                            self.parts.cold.mac,
                        );
                        match self.parts.channel.channel().ghz2_4_channel() {
                            Some(channel) => {
                                self.parts.asks.channel.ask(channel);
                                Radio::Tuning { rest, mac }
                            }
                            // Of a band that this radio does not have.
                            None => {
                                let why = Why::Failed(StartFailure::Channel);
                                self.given_up(rest, mac.give_up(), why)
                            }
                        }
                    }
                },
                (Radio::Tuning { rest, mac }, _) => match self.parts.asks.channel.poll(cx) {
                    Poll::Pending => {
                        self.parts.radio = Radio::Tuning { rest, mac };
                        return Poll::Pending;
                    }
                    Poll::Ready(tuned) => match (tuned, goal) {
                        (Ok(cap), Goal::Run) => {
                            let channel = self.parts.channel.permitted();
                            self.parts.powers.tuned(channel, cap);
                            self.parts.radio = Radio::Runs(self.opens(rest, mac));
                            return Poll::Ready(Came::Runs);
                        }
                        (Ok(_), Goal::Stop) => self.given_up(rest, mac.give_up(), Why::Stop),
                        (Err(TuneFailed), _) => {
                            let why = Why::Failed(StartFailure::Channel);
                            self.given_up(rest, mac.give_up(), why)
                        }
                    },
                },
                (Radio::Leaving { line, mac, served }, _) => match self.parts.asks.channel.poll(cx)
                {
                    Poll::Pending => {
                        self.parts.radio = Radio::Leaving { line, mac, served };
                        return Poll::Pending;
                    }
                    // Whatever it says, the MAC goes to its reset.
                    Poll::Ready(_) => self.service_ends(line, mac, served),
                },
                (Radio::Ending { line, mac, stops }, _) => {
                    match self.parts.rx.poll_ended(&stops, &self.parts.hart, cx) {
                        Poll::Pending => {
                            self.parts.radio = Radio::Ending { line, mac, stops };
                            return Poll::Pending;
                        }
                        Poll::Ready(ended) => self.halts(line, mac, ended),
                    }
                }
                (
                    Radio::Resetting {
                        ring,
                        at,
                        line,
                        why,
                    },
                    _,
                ) => match self.parts.asks.reset.poll(cx) {
                    Poll::Pending => {
                        self.parts.radio = Radio::Resetting {
                            ring,
                            at,
                            line,
                            why,
                        };
                        return Poll::Pending;
                    }
                    Poll::Ready(mac) => {
                        let ring = match ring {
                            Behind::Rest(rest) => rest,
                            Behind::Published(ring) => ring.release(&mac),
                        };
                        // The reset ended every chain and took every key, rule and agreement. What
                        // was staged and not read goes back, and the places of dropped units are
                        // free.
                        self.tx.ended_by_reset(&mac);
                        self.parts.rx.at_reset();
                        self.parts.writes = LinkWrites::new();
                        let down = Down::by_reset(&mac);
                        self.parts.asks.home.ask(match why {
                            Why::Failed(StartFailure::Mac) => Home::NotReady(mac.into()),
                            Why::Stop
                            | Why::Failed(StartFailure::Radio | StartFailure::Channel) => {
                                Home::Ended(mac.into())
                            }
                        });
                        let rest = RestParts { ring, at, line };
                        Radio::Homing { rest, down, why }
                    }
                },
                (Radio::Homing { rest, down, why }, _) => {
                    return match self.parts.asks.home.poll(cx) {
                        Poll::Pending => {
                            self.parts.radio = Radio::Homing { rest, down, why };
                            Poll::Pending
                        }
                        Poll::Ready(()) => {
                            self.parts.radio = Radio::Rests(rest);
                            Poll::Ready(Came::Down(down, why))
                        }
                    };
                }
                // Not a case: the contract's rights ask nothing of a radio at rest or of one that
                // runs but its start and its stop, which leave it.
                (
                    radio @ (Radio::Rests(_)
                    | Radio::Runs(_)
                    | Radio::Moving(..)
                    | Radio::Unmoved(..)
                    | Radio::Taken),
                    _,
                ) => {
                    self.parts.radio = radio;
                    return Poll::Pending;
                }
            };
        }
    }

    /// The lent MAC asked to start, its ready edge looked at from now on.
    fn prepares(
        &mut self,
        mut rest: RestParts<C, W>,
        mac: ResetMac<C::Mac>,
        now: Instant,
    ) -> Radio<C, W> {
        let walker = W::Ring::walker(&mut rest.ring);
        match Preparing::begin(mac, walker, now, self.parts.cold.ready_within) {
            Ok(mac) => Radio::Preparing { rest, mac },
            Err(mac) => self.given_up(rest, mac, Why::Failed(StartFailure::Mac)),
        }
    }

    /// The channel's powers written and the core opened, the ring published and served, and last the handler's line opened: one
    /// stretch, in whose middle nothing ends.
    fn opens(&mut self, rest: RestParts<C, W>, mac: PreparedMac<C::Mac>) -> Runs<C, W> {
        let RestParts { ring, at, line } = rest;
        let mut open = mac.open(self.parts.powers.table());
        let (ring, walker) = self.parts.rx.publish(ring, &mut open);
        let mac = MacRun::start(open, &walker);
        self.parts.writes = LinkWrites::new();
        let served = self.parts.rx.start(at, (ring, walker), &self.parts.hart);
        let line = MacSeen::listen(&mut self.parts.seen, line);
        Runs { line, mac, served }
    }

    /// The service of the ring told to end, behind the handler's closed line.
    fn service_ends(
        &mut self,
        line: C::Line,
        mac: MacRun<C::Mac>,
        served: W::Serving,
    ) -> Radio<C, W> {
        match self.parts.rx.stop(served, &self.parts.hart) {
            Ending::Ended(ended) => self.halts(line, mac, ended),
            Ending::Waits(stops) => Radio::Ending { line, mac, stops },
        }
    }

    /// The MAC halted, its banks closed, and its reset asked. The chains on the air end with it.
    fn halts(
        &mut self,
        line: C::Line,
        mac: MacRun<C::Mac>,
        ended: Ended<W::Resting, W::Ring>,
    ) -> Radio<C, W> {
        let Ended {
            at,
            ring,
            edge,
            record,
            outcome,
        } = ended;
        self.parts.last = LastRun { record, outcome };
        self.parts
            .asks
            .reset
            .ask(mac.halt(&line, edge, &self.parts.counter));
        Radio::Resetting {
            ring: Behind::Published(ring),
            at,
            line,
            why: Why::Stop,
        }
    }

    /// The reset asked of a MAC that was asked to start and does not run.
    fn given_up(&mut self, rest: RestParts<C, W>, mac: HaltedMac<C::Mac>, why: Why) -> Radio<C, W> {
        self.parts.asks.reset.ask(mac);
        let RestParts { ring, at, line } = rest;
        Radio::Resetting {
            ring: Behind::Rest(ring),
            at,
            line,
            why,
        }
    }

    /// The MAC quiet and the channel asked.
    fn moves(&mut self, mut runs: Runs<C, W>, to: SupportedChannel<C::Caps>) -> Radio<C, W> {
        let quiet = match (runs.mac.now(), self.tx.nothing_out()) {
            (Run::Up(up), Poll::Ready(out)) => up.quiet(out, &self.parts.counter).is_ok(),
            // Not a case: the gate is shut before a retune's request, behind the last chain's end.
            _ => false,
        };
        match (quiet, to.channel().ghz2_4_channel()) {
            (true, Some(channel)) => {
                self.parts.asks.channel.ask(channel);
                Radio::Moving(runs, to)
            }
            // Of a band that this radio does not have.
            (true, None) => Radio::Unmoved(runs, RetuneCause::Channel),
            (false, _) => Radio::Unmoved(runs, RetuneCause::Mac),
        }
    }

    /// Whether every unit and every transmit buffer is home. Asked of a stopped radio, behind the
    /// last round: what it takes home it tells to none.
    fn units_home(&mut self) -> Option<UnitsHome<'id>> {
        let places = self.parts.rx.home().ok()?;
        let buffers = self.tx.home().ok()?;
        Some(self.rights.units_home(buffers, places))
    }
}

impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide<Ring: PublishedRing<Mac = C::Mac>>>
    RadioPort<'id> for Port<'_, 'id, C, T, W>
{
    type Channel = SupportedChannel<C::Caps>;

    /// What an ended run indicated is let go, and the session is asked for the MAC.
    fn start(
        &mut self,
        stopped: Stopped<'id>,
        channel: Self::Channel,
        _now: Instant,
    ) -> Starting<'id> {
        self.parts
            .needs
            .begin(&mut self.parts.seen, &mut self.parts.session);
        self.parts.channel = channel;
        self.parts.radio = match self.take() {
            Radio::Rests(rest) => {
                self.parts.asks.mac.ask(NeedsMac);
                Radio::Asked(rest)
            }
            // Not a case: a stopped radio rests.
            other => other,
        };
        self.rights.start(stopped)
    }

    fn poll_start(
        &mut self,
        starting: Starting<'id>,
        cx: &mut Context<'_>,
        now: Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>> {
        match self.advance(Goal::Run, cx, now) {
            Poll::Pending => Ok(StartPoll::Pending(starting)),
            Poll::Ready(Came::Runs) => {
                let (running, live) = self.rights.started(starting);
                Ok(StartPoll::Running(running, live))
            }
            Poll::Ready(Came::Down(down, why)) => {
                // What rose meanwhile has its answer with the failure.
                self.parts.needs.answered();
                Err(StartFailed {
                    stopped: self.rights.start_failed(starting, down),
                    cause: match why {
                        Why::Failed(cause) => cause,
                        // Not a case: no stop was asked.
                        Why::Stop => StartFailure::Radio,
                    },
                })
            }
        }
    }

    fn retune(
        &mut self,
        running: Running<'id>,
        live: LiveRunning<'id>,
        channel: Self::Channel,
        _now: Instant,
    ) -> Retuning<'id> {
        self.parts.radio = match self.take() {
            Radio::Runs(runs) => self.moves(runs, channel),
            // Not a case: a running radio runs.
            other => other,
        };
        self.rights.retune(running, live)
    }

    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>> {
        let (radio, failed) = match self.take() {
            Radio::Moving(mut runs, to) => match self.parts.asks.channel.poll(cx) {
                Poll::Pending => (Radio::Moving(runs, to), None),
                Poll::Ready(Ok(cap)) => {
                    self.parts.channel = to;
                    self.parts.powers.tuned(to.permitted(), cap);
                    if let Run::Quiet(quiet) = runs.mac.now() {
                        let RunUp { .. } = quiet.resume(self.parts.powers.table());
                    }
                    self.parts.radio = Radio::Runs(runs);
                    let (running, live) = self.rights.retuned(retuning);
                    return Ok(RetunePoll::Running(running, live));
                }
                Poll::Ready(Err(TuneFailed)) => {
                    let cause = RetuneCause::Channel;
                    (Radio::Unmoved(runs, cause), Some(cause))
                }
            },
            Radio::Unmoved(runs, cause) => (Radio::Unmoved(runs, cause), Some(cause)),
            // Not a case: a retune moves.
            other => (other, None),
        };
        self.parts.radio = radio;
        match failed {
            None => Ok(RetunePoll::Pending(retuning)),
            Some(cause) => Err(RetuneFailure {
                failed: self.rights.retune_failed(retuning),
                cause,
            }),
        }
    }

    /// The handler's line closes first of all, where a run has it open.
    fn stop(&mut self, _right: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id> {
        self.parts.needs.answered();
        self.parts.radio = match self.take() {
            Radio::Runs(Runs { line, mac, served })
            | Radio::Unmoved(Runs { line, mac, served }, _) => {
                self.service_ends(line.close(), mac, served)
            }
            Radio::Moving(Runs { line, mac, served }, _) => {
                let line = line.close();
                Radio::Leaving { line, mac, served }
            }
            // On its way: the polls of the stop give its MAC up.
            other => other,
        };
        self.rights.stop(from)
    }

    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        cx: &mut Context<'_>,
        now: Instant,
    ) -> StopPoll<'id> {
        match self.advance(Goal::Stop, cx, now) {
            Poll::Ready(Came::Down(down, _)) => {
                StopPoll::Stopped(self.rights.stopped(stopping, down))
            }
            // Not a case: a stop makes no run.
            Poll::Ready(Came::Runs) | Poll::Pending => StopPoll::Pending(stopping),
        }
    }

    /// Its loans and its rooms come home by a pend of the port's line.
    fn poll_units_home(&mut self, _cx: &mut Context<'_>) -> Poll<UnitsHome<'id>> {
        self.units_home().map_or(Poll::Pending, Poll::Ready)
    }

    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.rights.retire(stopped, units)
    }

    fn release(&mut self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id> {
        self.rights.release(rooms, right)
    }
}
