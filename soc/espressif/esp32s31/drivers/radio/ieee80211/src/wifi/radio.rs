//! The radio's life in the port: where the radio is, and the way from there to where a right wants
//! it.
//!
//! | Position | Its steps | Waits for |
//! |---|---|---|
//! | [`Radio::Rests`] | | |
//! | [`Radio::Rises`] | [`Rising::Asked`] | the MAC, its block reset |
//! | | [`Rising::Preparing`] | the MAC's ready edge, looked at by the clock ([`Preparing`]) |
//! | | [`Rising::Tuning`] | the first channel |
//! | [`Radio::Runs`] | [`Stands::OnChannel`] | |
//! | | [`Stands::Goes`] | the end of the last chain |
//! | | [`Stands::Moving`] | the new channel, the MAC quiet |
//! | | [`Stands::ToClose`] | the end of the last chain |
//! | | [`Stands::Turns`] | RF closed or open, the MAC quiet |
//! | | [`Stands::Asleep`] | its waking, or a stop |
//! | | [`Stands::Unmoved`] | the stop, alone |
//! | [`Radio::Falls`] | [`Falling::Leaving`] | what the stop interrupted: the channel of a move, or RF's turn |
//! | | [`Falling::Resetting`] | the MAC at its reset |
//! | | [`Falling::Homing`] | the session's word that the MAC is home |
//!
//! A position holds what exists in it. What a running radio is made of is the same on its channel, on
//! the way to another and where that failed: its parts stay where they are, and a change of the
//! channel writes [`Stands`] beside them alone.
//!
//! **A right names a goal, and its poll drives the radio there from wherever it is.** The contract's
//! rights make the wrong pairs impossible, but no pair is left without an answer: what a poll finds is
//! told as it is, and each poll ends.
//!
//! | The poll of | drives to | finds the radio at rest, or brings it there |
//! |---|---|---|
//! | a start | a run | it did not come up: the start failed |
//! | a stop | rest | it is stopped |
//! | a move | its channel | it does not run: the move failed, and a stop follows |
//! | a close | sleep | the same |
//! | a waking | the channel that it slept on | the same |
//!
//! Behind every end the port holds what it held before its first start, and the next start is as that
//! one.
//!
//! **What waits, waits by the port's line or by the clock.** The session's answers
//! and the end of a chain pend the port's task. The next look at the ready edge and
//! the bound of a chain are the port's deadline ([`PortWake::deadline`]): whoever polls it, polls then.

use core::task::{Context, Poll};

use crate::client::{HaltedMac, PreparedMac, ResetMac};
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Asleep, ClosePoll, Closing, Ieee80211Capabilities, RadioPort, Released, Retired, RetuneCause,
    RetuneFailure, RetunePoll, Retuning, RoomsHome, Running, StartFailed, StartFailure, StartPoll,
    Starting, StopFrom, StopPoll, StopRight, Stopped, Stopping, SupportedChannel, UnitsHome,
    WakePoll, Waking,
};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;

use super::{Port, PortTypes, ReceiveSide, TransmitSide};
use crate::{
    ClosedLine, MacSeen, OpenLine, PublishedRing,
    life::Down,
    link::{self, Home, NeedsMac, NoRadio, RfFailed, RfTo, TuneFailed},
    run::{MacRun, Run, RunUp},
    server::Ended,
    start::{Looked, Preparing},
    transmit::AirOut,
    writes::LinkWrites,
};

/// What a stopped radio's port holds for its next start.
pub struct RestParts<C: PortTypes, W: ReceiveSide> {
    /// The ring at rest.
    pub ring: <W::Ring as PublishedRing>::Rest,
    /// The ends of the ring's server.
    pub at: W::Resting,
    /// The line of the MAC's handler, closed.
    pub line: C::Line,
}

/// The MAC's way back to the session, of the port's names.
type WayHome<C> = link::WayHome<<C as PortTypes>::Notify, <C as PortTypes>::Mac>;

/// A radio at rest, with the proof that it is down.
pub(super) struct AtRest<C: PortTypes, W: ReceiveSide> {
    pub(super) parts: RestParts<C, W>,
    way: WayHome<C>,
    down: Down,
}

impl<C: PortTypes, W: ReceiveSide> AtRest<C, W> {
    pub(super) const fn new(parts: RestParts<C, W>, way: WayHome<C>, down: Down) -> Self {
        Self { parts, way, down }
    }
}

/// A run: the MAC open, the ring served.
pub(super) struct Runs<C: PortTypes, W: ReceiveSide> {
    /// The handler's line, open but behind an entry that closed it. It goes first where a run is let
    /// go.
    pub(super) line: <C::Line as ClosedLine>::Open,
    pub(super) mac: MacRun<C::Mac>,
    pub(super) served: W::Serving,
    way: WayHome<C>,
}

/// Where the radio is ([the module](self)).
pub(super) enum Radio<C: PortTypes, W: ReceiveSide> {
    Rests(AtRest<C, W>),
    Rises(RestParts<C, W>, WayHome<C>, Rising<C>),
    Runs(Runs<C, W>, Stands<C::Caps>),
    Falls(Falling<C, W>),
    /// A call of the port has it. A poll gives the position away through `&mut self` and puts the
    /// next one in its place before it returns, so nobody else sees this one.
    Taken,
}

/// A radio on its way up.
pub(super) enum Rising<C: PortTypes> {
    Asked,
    Preparing(Preparing<C::Mac>),
    Tuning(PreparedMac<C::Mac>, Ghz2_4Channel),
}

/// Where a running radio stands.
#[derive(Clone, Copy)]
pub(super) enum Stands<Caps> {
    /// On the port's channel.
    OnChannel,
    /// It is to move to a channel, once no chain of its is out.
    Goes(SupportedChannel<Caps>),
    /// On the way to the channel that it was asked, the port's once it is confirmed, with the powers
    /// there.
    Moving(SupportedChannel<Caps>, Ghz2_4Channel),
    /// Its move failed.
    Unmoved(RetuneCause),
    /// RF is to be closed, once no chain of its is out.
    ToClose,
    /// RF is asked to be so, the MAC quiet.
    Turns(RfTo),
    /// RF is closed.
    Asleep,
}

/// What of the session a run that ends has in work, and waits for before its MAC is halted.
#[derive(Clone, Copy)]
pub(super) enum Awaits {
    Channel(Ghz2_4Channel),
    Rf(RfTo),
}

/// A radio on its way down.
pub(super) enum Falling<C: PortTypes, W: ReceiveSide> {
    Leaving {
        line: C::Line,
        mac: MacRun<C::Mac>,
        served: W::Serving,
        way: WayHome<C>,
        asked: Awaits,
    },
    Resetting {
        ring: Behind<W::Ring>,
        at: W::Resting,
        line: C::Line,
        reset: link::InWork<HaltedMac<C::Mac>, ResetMac<C::Mac>, C::Notify>,
        home: link::Ask<Home<C::Mac>, (), C::Notify>,
        why: Why,
    },
    Homing {
        parts: RestParts<C, W>,
        reset: link::Ask<HaltedMac<C::Mac>, ResetMac<C::Mac>, C::Notify>,
        home: link::InWork<Home<C::Mac>, (), C::Notify>,
        down: Down,
        why: Why,
    },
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

/// Where a poll drives the radio.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Goal {
    Run,
    Rest,
}

/// Where a way ended.
enum Came {
    Runs,
    /// At rest, by the proof of it. What failed, where its start did.
    Down(Down, Option<StartFailure>),
}

/// What a step came to, the position behind it in its place.
enum Step {
    /// To the next one.
    On,
    /// It waits where it is.
    Waits,
    /// To rest, by the proof of it.
    Down(Why, Down),
}

impl<C: PortTypes, W: ReceiveSide> Radio<C, W> {
    /// The run, while the MAC is open and no stop was asked.
    pub(super) const fn runs(&mut self) -> Option<&mut Runs<C, W>> {
        match self {
            Self::Runs(runs, _) => Some(runs),
            _ => None,
        }
    }

    /// [`Self::runs`], to read.
    pub(super) const fn run(&self) -> Option<&Runs<C, W>> {
        match self {
            Self::Runs(runs, _) => Some(runs),
            _ => None,
        }
    }

    /// The instant of the next look at the MAC's ready edge.
    pub(super) const fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Rises(_, _, Rising::Preparing(mac)) => Some(mac.next()),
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
            match (&self.parts.radio, goal) {
                // Where a start finds it so, it did not come up.
                (Radio::Rests(rest), _) => {
                    return Poll::Ready(Came::Down(rest.down.shown(), None));
                }
                (Radio::Runs(..), Goal::Run) => return Poll::Ready(Came::Runs),
                (Radio::Runs(..), Goal::Rest)
                | (Radio::Rises(..) | Radio::Falls(_) | Radio::Taken, _) => {}
            }
            let step = match self.take() {
                Radio::Rises(parts, way, rising) => self.rises((parts, way), rising, goal, cx, now),
                Radio::Falls(falling) => self.falls_on(falling, cx),
                Radio::Runs(runs, stands) => {
                    self.parts.radio = Radio::Falls(self.falls(runs, stands));
                    Step::On
                }
                // Nobody sees the last: whoever takes the position puts the next one in its place.
                rest @ (Radio::Rests(_) | Radio::Taken) => {
                    self.parts.radio = rest;
                    Step::Waits
                }
            };
            match step {
                Step::On => {}
                Step::Waits => return Poll::Pending,
                Step::Down(why, down) => {
                    let failed = match why {
                        Why::Stop => None,
                        Why::Failed(at) => Some(at),
                    };
                    return Poll::Ready(Came::Down(down, failed));
                }
            }
        }
    }

    /// The position is `radio`, and the way goes on from it.
    fn on(&mut self, radio: Radio<C, W>) -> Step {
        self.parts.radio = radio;
        Step::On
    }

    /// The position is `radio`, which waits.
    fn waits(&mut self, radio: Radio<C, W>) -> Step {
        self.parts.radio = radio;
        Step::Waits
    }

    /// The radio is at rest.
    fn rests(&mut self, rest: AtRest<C, W>, why: Why) -> Step {
        let down = rest.down.shown();
        self.parts.radio = Radio::Rests(rest);
        Step::Down(why, down)
    }

    /// A step of the way up; towards rest, it gives up what was begun.
    fn rises(
        &mut self,
        (mut parts, way): (RestParts<C, W>, WayHome<C>),
        rising: Rising<C>,
        goal: Goal,
        cx: &mut Context<'_>,
        now: Instant,
    ) -> Step {
        match (rising, goal) {
            (Rising::Asked, _) => match self.parts.asks.mac.poll(NeedsMac, cx) {
                Poll::Pending => self.waits(Radio::Rises(parts, way, Rising::Asked)),
                // The session has none, or its run was let go: nothing began.
                Poll::Ready(none @ (None | Some(Err(_)))) => {
                    let none = none.and_then(Result::err).unwrap_or(NoRadio::LetGo);
                    let rest = AtRest::new(parts, way, Down::no_mac(none));
                    self.rests(rest, Why::Failed(StartFailure::Radio))
                }
                Poll::Ready(Some(Ok(mac))) => match goal {
                    Goal::Run => {
                        let radio = self.prepares(parts, way, mac, now);
                        self.on(radio)
                    }
                    // Nothing was asked of it: it goes home as it came.
                    Goal::Rest => {
                        let down = Down::by_reset(&mac);
                        let mac = Home::Ended(mac.into());
                        self.on(Radio::Falls(homes(parts, way, mac, down, Why::Stop)))
                    }
                },
            },
            (Rising::Preparing(mac), Goal::Rest) => {
                self.on(given_up(parts, way, mac.give_up(), Why::Stop))
            }
            (Rising::Preparing(mac), Goal::Run) => match mac.look(now) {
                Looked::Later(mac) => self.waits(Radio::Rises(parts, way, Rising::Preparing(mac))),
                Looked::Never(mac) => {
                    self.on(given_up(parts, way, mac, Why::Failed(StartFailure::Mac)))
                }
                Looked::Ready(ready) => {
                    let walker = W::Ring::walker(&mut parts.ring);
                    let mac = ready.configure(
                        walker,
                        &mut self.parts.cold.platform,
                        self.parts.cold.mac,
                        C::UNITS_PER_INTERRUPT,
                    );
                    let radio = match self.parts.channel.channel().ghz2_4_channel() {
                        Some(channel) => Radio::Rises(parts, way, Rising::Tuning(mac, channel)),
                        // Of a band that this radio does not have.
                        None => {
                            let why = Why::Failed(StartFailure::Channel);
                            given_up(parts, way, mac.give_up(), why)
                        }
                    };
                    self.on(radio)
                }
            },
            (Rising::Tuning(mac, asked), _) => {
                match (self.parts.asks.channel.poll(asked, cx), goal) {
                    (Poll::Pending, _) => {
                        self.waits(Radio::Rises(parts, way, Rising::Tuning(mac, asked)))
                    }
                    (Poll::Ready(Some(Ok(cap))), Goal::Run) => {
                        let channel = self.parts.channel.permitted();
                        self.parts.powers.started(channel, cap);
                        let runs = self.opens(parts, way, mac);
                        self.on(Radio::Runs(runs, Stands::OnChannel))
                    }
                    (Poll::Ready(Some(Ok(_))), Goal::Rest) => {
                        self.on(given_up(parts, way, mac.give_up(), Why::Stop))
                    }
                    // It was not tuned, or nobody is there to do it.
                    (Poll::Ready(None | Some(Err(TuneFailed))), _) => {
                        let why = Why::Failed(StartFailure::Channel);
                        self.on(given_up(parts, way, mac.give_up(), why))
                    }
                }
            }
        }
    }

    /// A step of the way down.
    fn falls_on(&mut self, falling: Falling<C, W>, cx: &mut Context<'_>) -> Step {
        let falling = match falling {
            Falling::Leaving {
                line,
                mac,
                served,
                way,
                asked,
            } => match match asked {
                Awaits::Channel(channel) => self.parts.asks.channel.poll(channel, cx).map(|_| ()),
                Awaits::Rf(to) => self.parts.asks.rf.poll(to, cx).map(|_| ()),
            } {
                Poll::Pending => {
                    return self.waits(Radio::Falls(Falling::Leaving {
                        line,
                        mac,
                        served,
                        way,
                        asked,
                    }));
                }
                // Whatever it says, the MAC goes to its reset.
                Poll::Ready(()) => self.halts(line, mac, served, way),
            },
            Falling::Resetting {
                ring,
                at,
                line,
                reset,
                home,
                why,
            } => match link::poll_served(reset, cx) {
                Err(reset) => {
                    return self.waits(Radio::Falls(Falling::Resetting {
                        ring,
                        at,
                        line,
                        reset,
                        home,
                        why,
                    }));
                }
                Ok((mac, reset)) => {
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
                    let mac = match why {
                        Why::Failed(StartFailure::Mac) => Home::NotReady(mac.into()),
                        Why::Stop | Why::Failed(StartFailure::Radio | StartFailure::Channel) => {
                            Home::Ended(mac.into())
                        }
                    };
                    let parts = RestParts { ring, at, line };
                    homes(parts, link::WayHome { reset, home }, mac, down, why)
                }
            },
            Falling::Homing {
                parts,
                reset,
                home,
                down,
                why,
            } => {
                return match link::poll_served(home, cx) {
                    Err(home) => self.waits(Radio::Falls(Falling::Homing {
                        parts,
                        reset,
                        home,
                        down,
                        why,
                    })),
                    Ok(((), home)) => {
                        self.rests(AtRest::new(parts, link::WayHome { reset, home }, down), why)
                    }
                };
            }
        };
        self.on(Radio::Falls(falling))
    }

    /// The lent MAC asked to start, its ready edge looked at from now on.
    fn prepares(
        &mut self,
        mut parts: RestParts<C, W>,
        way: WayHome<C>,
        mac: ResetMac<C::Mac>,
        now: Instant,
    ) -> Radio<C, W> {
        let walker = W::Ring::walker(&mut parts.ring);
        let mac = Preparing::begin(mac, walker, now, self.parts.cold.ready_within);
        Radio::Rises(parts, way, Rising::Preparing(mac))
    }

    /// The channel's powers written and the core opened, the ring published and served, and last the handler's line opened: one
    /// stretch, in whose middle nothing ends.
    fn opens(
        &mut self,
        parts: RestParts<C, W>,
        way: WayHome<C>,
        mac: PreparedMac<C::Mac>,
    ) -> Runs<C, W> {
        let RestParts { ring, at, line } = parts;
        let mut open = mac.open(self.parts.powers.table());
        let (ring, walker) = self.parts.rx.publish(ring, &mut open);
        let mac = MacRun::start(open, &walker);
        self.parts.writes = LinkWrites::new();
        let served = self.parts.rx.start(at, (ring, walker));
        let line = MacSeen::listen(&mut self.parts.seen, line);
        Runs {
            line,
            mac,
            served,
            way,
        }
    }

    /// A run ends. The handler's line closes first of all.
    fn falls(&mut self, runs: Runs<C, W>, stands: Stands<C::Caps>) -> Falling<C, W> {
        let Runs {
            line,
            mac,
            served,
            way,
        } = runs;
        let line = line.close();
        match stands {
            Stands::OnChannel
            | Stands::Goes(_)
            | Stands::Unmoved(_)
            | Stands::ToClose
            | Stands::Asleep => self.halts(line, mac, served, way),
            Stands::Moving(_, asked) => Falling::Leaving {
                line,
                mac,
                served,
                way,
                asked: Awaits::Channel(asked),
            },
            Stands::Turns(to) => Falling::Leaving {
                line,
                mac,
                served,
                way,
                asked: Awaits::Rf(to),
            },
        }
    }

    /// Behind the handler's closed line: the ring's service ended, the MAC halted, its banks closed, and its reset asked. The chains on the air end with it.
    fn halts(
        &mut self,
        line: C::Line,
        mac: MacRun<C::Mac>,
        served: W::Serving,
        way: WayHome<C>,
    ) -> Falling<C, W> {
        let Ended {
            at,
            ring,
            edge,
            record,
        } = self.parts.rx.stop(served);
        self.parts.last = record;
        let link::WayHome { reset, home } = way;
        let reset = reset.ask(mac.halt(&line, edge, &self.parts.counter));
        Falling::Resetting {
            ring: Behind::Published(ring),
            at,
            line,
            reset,
            home,
            why: Why::Stop,
        }
    }

    /// A running radio on towards where it is to stand: on a channel or asleep. What failed, where it does not come there;
    /// only a stop leaves that.
    fn goes(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), RetuneCause>> {
        // One that does not run is moved nowhere.
        let Radio::Runs(runs, stands) = &mut self.parts.radio else {
            return Poll::Ready(Err(RetuneCause::Mac));
        };
        if let Stands::Goes(_) | Stands::ToClose = *stands {
            let quiet = match self.tx.out() {
                AirOut::Ends => return Poll::Pending,
                AirOut::UntilReset => false,
                AirOut::Nothing(out) => match runs.mac.now() {
                    Run::Up(up) => up.quiet(out, &self.parts.counter).is_ok(),
                    Run::Quiet(_) => true,
                    Run::Out => false,
                },
            };
            *stands = match *stands {
                _ if !quiet => Stands::Unmoved(RetuneCause::Mac),
                Stands::Goes(to) => moving(to),
                _ => Stands::Turns(RfTo::Close),
            };
        }
        if let Stands::Turns(to) = *stands {
            *stands = match (self.parts.asks.rf.poll(to, cx), to) {
                (Poll::Pending, _) => return Poll::Pending,
                (Poll::Ready(None | Some(Err(RfFailed))), _) => Stands::Unmoved(RetuneCause::Rf),
                (Poll::Ready(Some(Ok(()))), RfTo::Close) => {
                    *stands = Stands::Asleep;
                    return Poll::Ready(Ok(()));
                }
                // RF is open again where it was closed. The channel is tuned anew as the board was shown to hear by
                // (`HW_S31_RF_CLOSED_UNDER_A_QUIET_MAC_20270102`).
                (Poll::Ready(Some(Ok(()))), RfTo::Wake) => moving(self.parts.channel),
            };
        }
        if let Stands::Moving(to, asked) = *stands {
            *stands = match self.parts.asks.channel.poll(asked, cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None | Some(Err(TuneFailed))) => Stands::Unmoved(RetuneCause::Channel),
                Poll::Ready(Some(Ok(cap))) => {
                    self.parts.channel = to;
                    self.parts.powers.tuned(to.permitted(), cap);
                    match runs.mac.now() {
                        Run::Quiet(quiet) => {
                            let RunUp { .. } = quiet.resume(self.parts.powers.table());
                            *stands = Stands::OnChannel;
                            return Poll::Ready(Ok(()));
                        }
                        Run::Up(_) | Run::Out => Stands::Unmoved(RetuneCause::Mac),
                    }
                }
            };
        }
        Poll::Ready(Err(match *stands {
            Stands::Unmoved(cause) => cause,
            Stands::OnChannel
            | Stands::Goes(_)
            | Stands::Moving(..)
            | Stands::ToClose
            | Stands::Turns(_)
            | Stands::Asleep => RetuneCause::Mac,
        }))
    }

    /// Whether every unit and every transmit buffer is home. Asked of a stopped radio, behind the
    /// last round: what it takes home it tells to none.
    fn units_home(&mut self) -> Option<UnitsHome<'id>> {
        let places = self.parts.rx.home().ok()?;
        let buffers = self.tx.home().ok()?;
        Some(self.rights.units_home(buffers, places))
    }
}

/// On the way to the channel `to`, where this radio has its band.
fn moving<Caps: Ieee80211Capabilities>(to: SupportedChannel<Caps>) -> Stands<Caps> {
    match to.channel().ghz2_4_channel() {
        Some(asked) => Stands::Moving(to, asked),
        None => Stands::Unmoved(RetuneCause::Channel),
    }
}

/// The reset asked of a MAC that was asked to start and does not run.
fn given_up<C: PortTypes, W: ReceiveSide>(
    parts: RestParts<C, W>,
    way: WayHome<C>,
    mac: HaltedMac<C::Mac>,
    why: Why,
) -> Radio<C, W> {
    let RestParts { ring, at, line } = parts;
    let link::WayHome { reset, home } = way;
    Radio::Falls(Falling::Resetting {
        ring: Behind::Rest(ring),
        at,
        line,
        reset: reset.ask(mac),
        home,
        why,
    })
}

/// The MAC goes home, `down` made of it.
fn homes<C: PortTypes, W: ReceiveSide>(
    parts: RestParts<C, W>,
    way: WayHome<C>,
    mac: Home<C::Mac>,
    down: Down,
    why: Why,
) -> Falling<C, W> {
    let link::WayHome { reset, home } = way;
    Falling::Homing {
        parts,
        reset,
        home: home.ask(mac),
        down,
        why,
    }
}

impl<'id, C: PortTypes, T: TransmitSide, W: ReceiveSide<Ring: PublishedRing<Mac = C::Mac>>>
    RadioPort<'id> for Port<'_, 'id, C, T, W>
{
    type Channel = SupportedChannel<C::Caps>;

    /// What an ended run indicated is let go. The polls ask the session for the MAC.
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
            // The proof that it is down goes: it is asked up.
            Radio::Rests(AtRest { parts, way, .. }) => Radio::Rises(parts, way, Rising::Asked),
            // The polls of the start say what becomes of it.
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
            Poll::Ready(Came::Runs) => Ok(StartPoll::Running(self.rights.started(starting))),
            Poll::Ready(Came::Down(down, failed)) => {
                // What rose meanwhile has its answer with the failure.
                self.parts.needs.answered();
                Err(StartFailed {
                    stopped: self.rights.start_failed(starting, down),
                    // No level of it failed: the radio did not come up.
                    cause: failed.unwrap_or(StartFailure::Radio),
                })
            }
        }
    }

    /// The channel is noted. The polls move the radio there.
    fn retune(
        &mut self,
        running: Running<'id>,
        channel: Self::Channel,
        _now: Instant,
    ) -> Retuning<'id> {
        if let Radio::Runs(_, stands @ Stands::OnChannel) = &mut self.parts.radio {
            *stands = Stands::Goes(channel);
        }
        self.rights.retune(running)
    }

    /// The MAC goes quiet behind the end of its last chain, and only then is the channel asked.
    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>> {
        match self.goes(cx) {
            Poll::Pending => Ok(RetunePoll::Pending(retuning)),
            Poll::Ready(Ok(())) => Ok(RetunePoll::Running(self.rights.retuned(retuning))),
            Poll::Ready(Err(cause)) => Err(RetuneFailure {
                failed: self.rights.retune_failed(retuning),
                cause,
            }),
        }
    }

    /// The close is noted. The polls bring RF there.
    ///
    /// SOURCE: the order is the vendor's (complete pinned `libnet80211[ieee80211_ioctl.o]::wifi_rf_phy_disable`, as
    /// `libpp[pm.o]::pm_sleep` calls it): the MAC's stop asked and waited for, then the PHY. Between the two he disables
    /// the receive walker too, and here it stays enabled: `HW_S31_RF_CLOSED_UNDER_A_QUIET_MAC_20270102`.
    fn sleep(&mut self, running: Running<'id>, _now: Instant) -> Closing<'id> {
        if let Radio::Runs(_, stands @ Stands::OnChannel) = &mut self.parts.radio {
            *stands = Stands::ToClose;
        }
        self.rights.close(running)
    }

    fn poll_sleep(
        &mut self,
        closing: Closing<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<ClosePoll<'id>, RetuneFailure<'id>> {
        match self.goes(cx) {
            Poll::Pending => Ok(ClosePoll::Pending(closing)),
            Poll::Ready(Ok(())) => Ok(ClosePoll::Asleep(self.rights.closed(closing))),
            Poll::Ready(Err(cause)) => Err(RetuneFailure {
                failed: self.rights.close_failed(closing),
                cause,
            }),
        }
    }

    /// The waking is noted. The polls bring RF back, and the port to its channel.
    ///
    /// SOURCE: as [`Self::sleep`] (complete pinned `libnet80211[ieee80211_ioctl.o]::wifi_rf_phy_enable`, as
    /// `libpp[pm.o]::pm_dream` calls it): the PHY, then the MAC's stop let go.
    fn wake(&mut self, asleep: Asleep<'id>, _now: Instant) -> Waking<'id> {
        if let Radio::Runs(_, stands @ Stands::Asleep) = &mut self.parts.radio {
            *stands = Stands::Turns(RfTo::Wake);
        }
        self.rights.wake(asleep)
    }

    fn poll_wake(
        &mut self,
        waking: Waking<'id>,
        cx: &mut Context<'_>,
        _now: Instant,
    ) -> Result<WakePoll<'id>, RetuneFailure<'id>> {
        match self.goes(cx) {
            Poll::Pending => Ok(WakePoll::Pending(waking)),
            Poll::Ready(Ok(())) => Ok(WakePoll::Running(self.rights.woken(waking))),
            Poll::Ready(Err(cause)) => Err(RetuneFailure {
                failed: self.rights.wake_failed(waking),
                cause,
            }),
        }
    }

    /// The handler's line closes first of all, where a run has it open.
    fn stop(&mut self, _right: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id> {
        self.parts.needs.answered();
        self.parts.radio = match self.take() {
            Radio::Runs(runs, stands) => Radio::Falls(self.falls(runs, stands)),
            // The polls of the stop bring it to rest from where it is.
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
        match self.advance(Goal::Rest, cx, now) {
            Poll::Ready(Came::Down(down, _)) => {
                StopPoll::Stopped(self.rights.stopped(stopping, down))
            }
            // Towards rest no run stands: a way that came to one goes on down at the next poll.
            Poll::Ready(Came::Runs) | Poll::Pending => StopPoll::Pending(stopping),
        }
    }

    /// Its rooms come home by the engine, which takes the network's answers; the loan that comes home next wakes
    /// `cx`.
    fn poll_units_home(&mut self, cx: &mut Context<'_>) -> Poll<UnitsHome<'id>> {
        if let Some(units) = self.units_home() {
            return Poll::Ready(units);
        }
        self.parts.rx.waits_home(cx);
        // What came before it was written there told nobody.
        self.units_home().map_or(Poll::Pending, Poll::Ready)
    }

    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        self.rights.retire(stopped, units)
    }

    fn release(&mut self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id> {
        self.rights.release(rooms, right)
    }
}
