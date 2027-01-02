//! The machine that walks a move of the radio: the gate shuts, the radio is retuned, the gate opens
//! there, and behind an absence of the station's the same way home. A sleep goes nowhere: RF is closed in place of the
//! retune, and woken where it was.
//!
//! **A sleep ends before its time as somebody waits for the air** ([`WhoWaits`]): the engine is asked as the gate was found
//! shut, before the close, and at every turn of the sleep, the first right behind the close. So what comes in any of its
//! states is seen, and whoever lays something for the station pends the level, whose pass is a turn.
//!
//! It touches no port and no engine. [`Mover::step`] takes one [`Input`] and returns a [`Step`]: a
//! question that is answered at once carries its answer's methods, and everything else rests. The
//! retune is the installation machine's ([`Rests::Retune`]), whose end comes back
//! ([`Input::Ended`]).
//!
//! **One move at a time, by the permit.** An order brings the controller's permit of the run
//! ([`LiveRuns`]), of which a run has one, and the move's end gives it back. So whoever orders
//! has seen the last one's end, and nothing but the move retunes, halts or releases meanwhile.

use core::mem::{self, MaybeUninit};

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::ShutGate;
use oer_protocols_ieee80211_core_datapath::engine::{
    Announced, Arrival, Arrived, Leaves, Stays, WhoWaits,
};
use oer_protocols_ieee80211_wire::ap::profile::ApChannel;

#[cfg(test)]
mod tests;

use crate::{End, Live, LiveAsleep, LiveRuns, Permit, Request, Unreached};

/// The clock's step.
const LEAST: Duration = Duration::from_micros(1);

/// The running radio with the channel that it stands on: the controller's permit and the home from which
/// a move goes.
#[must_use = "it holds the controller's permit"]
#[derive(Debug)]
pub struct Stands<'id, C> {
    pub permit: LiveRuns<'id>,
    pub on: C,
}

/// When a move may begin: the gate begins to close at the first instant and does not begin past the
/// second.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub not_before: Instant,
    pub not_after: Instant,
}

/// A move of a BSS of ours, by the word that it gave its clients: its channel and its first instant
/// are the announcement's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BssMove<C> {
    announced: Announced,
    to: C,
    not_after: Instant,
}

impl<C> BssMove<C> {
    /// The move that `announced` says, which does not begin past `not_after`. `permits` makes the
    /// port's channel of the announced one.
    ///
    /// # Errors
    ///
    /// Why that channel is none of the port's.
    pub fn new<E>(
        announced: Announced,
        not_after: Instant,
        permits: impl FnOnce(ApChannel) -> Result<C, E>,
    ) -> Result<Self, E> {
        Ok(Self {
            announced,
            to: permits(announced.target())?,
            not_after,
        })
    }
}

/// For whom the radio goes where.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Move<C> {
    /// The station alone goes away, and the radio is to come home at `back`: whatever else runs rests
    /// till then.
    Station {
        to: C,
        window: Window,
        back: Instant,
    },
    /// The radio's home moves. No BSS of ours runs.
    Home { to: C, window: Window },
    /// The radio's home becomes `to`, which has the primary channel that it stands on: whatever runs there
    /// goes on, a BSS of ours too.
    Widens { to: C, window: Window },
    /// It moves with our BSS.
    Bss(BssMove<C>),
    /// RF is closed and the radio stays where it is, for the station alone, whose access point heard that it sleeps. The
    /// way back begins at `back`, or as somebody waits for the air.
    Sleep { window: Window, back: Instant },
}

impl<C: Copy> Move<C> {
    /// What is asked of the radio under the shut gate.
    const fn goes(&self) -> Goes<C> {
        match self {
            Self::Station { to, .. } | Self::Home { to, .. } | Self::Widens { to, .. } => {
                Goes::To(*to)
            }
            Self::Bss(bss) => Goes::To(bss.to),
            Self::Sleep { back, .. } => Goes::ToSleep { back: *back },
        }
    }

    const fn window(&self) -> Window {
        match self {
            Self::Station { window, .. }
            | Self::Home { window, .. }
            | Self::Widens { window, .. }
            | Self::Sleep { window, .. } => *window,
            Self::Bss(bss) => Window {
                not_before: bss.announced.begins(),
                not_after: bss.not_after,
            },
        }
    }

    const fn leaves(&self) -> Leaves {
        match self {
            Self::Station { .. } => Leaves::Station,
            Self::Home { .. } => Leaves::Home,
            Self::Widens { .. } => Leaves::Widens,
            Self::Bss(bss) => Leaves::Bss(bss.announced),
            Self::Sleep { .. } => Leaves::Sleep,
        }
    }

    /// Whether an absence or a sleep is over before it began.
    fn is_over(&self, now: Instant) -> bool {
        match self {
            Self::Station { back, .. } | Self::Sleep { back, .. } => *back <= now,
            Self::Home { .. } | Self::Widens { .. } | Self::Bss(_) => false,
        }
    }
}

/// Where the radio goes under the shut gate.
#[derive(Clone, Copy, Debug)]
enum Goes<C> {
    To(C),
    ToSleep { back: Instant },
}

/// Why a move did not begin: the radio stands where it stood.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotBegun {
    /// Its time was over before the gate was shut.
    Late,
    /// It was given up first ([`Input::GiveUp`]).
    GivenUp,
    /// The engine does not let the radio leave so.
    Stays(Stays),
    /// It was to sleep, and somebody waited for the air as the gate was shut.
    Wanted,
}

/// The one end of a move. It gives the controller's permit back.
#[must_use = "a move's end holds the controller's permit"]
#[derive(Debug)]
pub enum MoveEnd<'id, C> {
    /// Nothing changed.
    NotBegun(NotBegun, Stands<'id, C>),
    /// The radio stands where the move ends, an absence's at home, and its gate is open. The next
    /// target time of a BSS that runs.
    Moved {
        next_beacon: Option<Instant>,
        stands: Stands<'id, C>,
    },
    /// The radio slept, and its gate is open again at `open`, where it was. Later than what the order's `back` left for
    /// the way, what it woke for may be over.
    Slept {
        open: Instant,
        stands: Stands<'id, C>,
    },
    /// It was given up on its way: the radio is on either channel or asleep, its gate open or not, and serves
    /// nobody. Its stop is to follow.
    GivenUp(Live<'id>),
    /// A retune did not come to its end, and the radio stops.
    Failed(Unreached, Permit<'id>),
}

/// What comes to the machine.
#[derive(Debug)]
pub enum Input<'id, C> {
    /// A move is ordered.
    Order(Move<C>, Stands<'id, C>),
    /// Look again: something of the engine moved, or the instant came that the last step named.
    Turn,
    /// The move is to end where it is, since the radio's stop follows.
    GiveUp,
    /// A request of the installation machine ended ([`crate::Ended::Request`]).
    Ended(Result<End, Unreached>, Permit<'id>),
}

/// What the machine asks of the gate, or how it rests.
#[must_use = "a step's question is to be answered, and its end told"]
pub enum Step<'m, 'id, C> {
    /// Is the gate shut?
    Shut(AskShut<'m, 'id, C>),
    /// The shut gate is to open.
    Open(AskOpen<'m, 'id, C>),
    /// Does somebody wait for the air of the sleeping radio?
    Sleeps(AskSleeps<'m, 'id, C>),
    Rests(Rests<'id, C>),
}

/// How a step rests: what is left is another's, or later.
#[must_use = "a retune is to be asked, and an end told"]
#[derive(Debug)]
pub enum Rests<'id, C> {
    /// The installation machine is asked this, a retune, a close or a waking. The move rests until the request's end.
    Asks(Request<'id, C>),
    /// The station is away, and the gate is open there. The move wants its turn at
    /// `back`.
    Away { back: Instant },
    /// The move ended.
    Ended(MoveEnd<'id, C>),
    /// The end of a request that was none of the move's: the controller's.
    Others(Result<End, Unreached>, Permit<'id>),
    /// Until the instant, when there is one, or until the engine moved.
    Until(Option<Instant>),
}

/// The gate's way to being shut. Dropped without an answer it is asked again at the next turn.
#[must_use = "the question is to be answered"]
pub struct AskShut<'m, 'id, C> {
    mover: &'m mut Mover<'id, C>,
    leaves: Leaves,
    now: Instant,
}

/// The gate's opening. Dropped without an answer it is asked again at the next turn.
#[must_use = "the question is to be answered"]
pub struct AskOpen<'m, 'id, C> {
    mover: &'m mut Mover<'id, C>,
    arrival: Arrival,
    now: Instant,
}

/// The look at who waits, while the radio sleeps. Dropped without an answer it is asked again at the next turn.
#[must_use = "the question is to be answered"]
pub struct AskSleeps<'m, 'id, C> {
    mover: &'m mut Mover<'id, C>,
}

/// Whether the gate closes for this move.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Closes {
    /// Not yet: nothing changed.
    No,
    Yes,
}

/// Where a move is on its way to.
#[derive(Clone, Copy, Debug)]
enum Leg<C> {
    There(Move<C>),
    /// Behind an absence.
    Home,
}

/// Whether what is under way goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GoesOn {
    Yes,
    /// It was given up, and ends with the retune.
    No,
}

/// As what the gate opens.
#[derive(Clone, Copy, Debug)]
enum Opens<C> {
    There(Move<C>),
    Home,
    /// It slept here.
    Woken,
    /// It never left.
    Stayed(NotBegun),
}

/// Where the move is. The controller's permit lies in each state but [`At::Idle`] and
/// [`At::Retunes`], [`At::Closes`] and [`At::Wakes`], whose request has it.
#[derive(Debug)]
enum At<'id, C> {
    /// No move is under way: the controller has its permit.
    Idle,
    /// The gate is to be shut.
    Shuts {
        stands: Stands<'id, C>,
        leg: Leg<C>,
        closes: Closes,
    },
    Retunes {
        home: C,
        leg: Leg<C>,
        goes_on: GoesOn,
    },
    /// The gate is to open.
    Opens {
        stands: Stands<'id, C>,
        opens: Opens<C>,
    },
    /// The station is away. `home` is where the radio goes back to.
    Away {
        permit: LiveRuns<'id>,
        home: C,
        back: Instant,
    },
    /// RF is being closed.
    Closes {
        on: C,
        back: Instant,
        goes_on: GoesOn,
    },
    /// RF is closed, until `back` or until somebody waits.
    Asleep {
        permit: LiveAsleep<'id>,
        on: C,
        back: Instant,
    },
    /// RF is being woken.
    Wakes { on: C, goes_on: GoesOn },
}

/// The machine. It is built in its place and reached by `&mut`.
#[derive(Debug)]
pub struct Mover<'id, C> {
    at: At<'id, C>,
}

impl<'id, C> Mover<'id, C> {
    /// The machine without a move, written into `place`.
    pub fn place(place: &mut MaybeUninit<Self>) -> &mut Self {
        place.write(Self { at: At::Idle })
    }
}

impl<'id, C: Copy> Mover<'id, C> {
    /// One input, then on as far as nothing has to be waited for.
    pub fn step(&mut self, input: Input<'id, C>, now: Instant) -> Step<'_, 'id, C> {
        match input {
            // Nothing is under way: the permit that comes here would lie in it.
            Input::Order(order, stands) => {
                self.at = At::Shuts {
                    stands,
                    leg: Leg::There(order),
                    closes: Closes::No,
                };
                self.go(now)
            }
            Input::Turn => self.go(now),
            Input::GiveUp => self.give_up(),
            Input::Ended(end, permit) => self.ended(end, permit, now),
        }
    }

    /// On from where it is.
    fn go(&mut self, now: Instant) -> Step<'_, 'id, C> {
        if let At::Away { back, .. } = &self.at {
            if now < *back {
                return Step::Rests(Rests::Until(Some(*back)));
            }
            self.goes_home();
        }
        if let At::Asleep { back, .. } = &self.at
            && *back <= now
        {
            return self.wakes();
        }
        match &self.at {
            At::Idle
            | At::Retunes { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Wakes { .. } => Step::Rests(Rests::Until(None)),
            At::Asleep { .. } => Step::Sleeps(AskSleeps { mover: self }),
            At::Shuts { leg, closes, .. } => {
                let leaves = match (leg, closes) {
                    (Leg::There(order), Closes::No) => {
                        let window = order.window();
                        if window.not_after < now || order.is_over(now) {
                            return self.not_begun(NotBegun::Late);
                        }
                        if now < window.not_before {
                            return Step::Rests(Rests::Until(Some(window.not_before)));
                        }
                        order.leaves()
                    }
                    (Leg::There(order), Closes::Yes) => order.leaves(),
                    (Leg::Home, _) => Leaves::Station,
                };
                Step::Shut(AskShut {
                    mover: self,
                    leaves,
                    now,
                })
            }
            At::Opens { opens, .. } => {
                let arrival = match opens {
                    Opens::There(order) => Arrival::There(order.leaves()),
                    Opens::Home => Arrival::Home,
                    Opens::Woken | Opens::Stayed(_) => Arrival::Stayed,
                };
                Step::Open(AskOpen {
                    mover: self,
                    arrival,
                    now,
                })
            }
        }
    }

    /// The absence is over: the gate is to be shut for the way home.
    fn goes_home(&mut self) {
        self.at = match mem::replace(&mut self.at, At::Idle) {
            At::Away { permit, home, .. } => At::Shuts {
                stands: Stands { permit, on: home },
                leg: Leg::Home,
                closes: Closes::No,
            },
            at @ (At::Idle
            | At::Shuts { .. }
            | At::Retunes { .. }
            | At::Opens { .. }
            | At::Closes { .. }
            | At::Asleep { .. }
            | At::Wakes { .. }) => at,
        };
    }

    /// The sleep is over.
    fn wakes(&mut self) -> Step<'_, 'id, C> {
        match mem::replace(&mut self.at, At::Idle) {
            At::Asleep { permit, on, .. } => {
                self.at = At::Wakes {
                    on,
                    goes_on: GoesOn::Yes,
                };
                // It has no time of its own: the port ends each waking.
                Step::Rests(Rests::Asks(Request::wake(permit, None)))
            }
            at @ (At::Idle
            | At::Shuts { .. }
            | At::Retunes { .. }
            | At::Opens { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Wakes { .. }) => {
                self.at = at;
                Step::Rests(Rests::Until(None))
            }
        }
    }

    /// The move does not begin, or did not.
    fn not_begun(&mut self, why: NotBegun) -> Step<'_, 'id, C> {
        match mem::replace(&mut self.at, At::Idle) {
            At::Shuts { stands, .. } | At::Opens { stands, .. } => {
                Step::Rests(Rests::Ended(MoveEnd::NotBegun(why, stands)))
            }
            at @ (At::Idle
            | At::Retunes { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Asleep { .. }
            | At::Wakes { .. }) => {
                self.at = at;
                Step::Rests(Rests::Until(None))
            }
        }
    }

    fn give_up(&mut self) -> Step<'_, 'id, C> {
        match mem::replace(&mut self.at, At::Idle) {
            At::Idle => Step::Rests(Rests::Until(None)),
            At::Shuts {
                stands,
                closes: Closes::No,
                leg: Leg::There(_),
            } => Step::Rests(Rests::Ended(MoveEnd::NotBegun(NotBegun::GivenUp, stands))),
            At::Shuts { stands, .. } | At::Opens { stands, .. } => {
                Step::Rests(Rests::Ended(MoveEnd::GivenUp(Live::Running(stands.permit))))
            }
            At::Away { permit, .. } => {
                Step::Rests(Rests::Ended(MoveEnd::GivenUp(Live::Running(permit))))
            }
            At::Asleep { permit, .. } => {
                Step::Rests(Rests::Ended(MoveEnd::GivenUp(Live::Asleep(permit))))
            }
            At::Closes { on, back, .. } => {
                self.at = At::Closes {
                    on,
                    back,
                    goes_on: GoesOn::No,
                };
                Step::Rests(Rests::Until(None))
            }
            At::Wakes { on, .. } => {
                self.at = At::Wakes {
                    on,
                    goes_on: GoesOn::No,
                };
                Step::Rests(Rests::Until(None))
            }
            // The request has the permit: its end comes, whatever it is.
            At::Retunes { home, leg, .. } => {
                self.at = At::Retunes {
                    home,
                    leg,
                    goes_on: GoesOn::No,
                };
                Step::Rests(Rests::Until(None))
            }
        }
    }

    /// A request ended: the move's own, when a retune of it is under way.
    fn ended(
        &mut self,
        end: Result<End, Unreached>,
        permit: Permit<'id>,
        now: Instant,
    ) -> Step<'_, 'id, C> {
        let at = mem::replace(&mut self.at, At::Idle);
        if let At::Idle
        | At::Shuts { .. }
        | At::Opens { .. }
        | At::Away { .. }
        | At::Asleep { .. } = &at
        {
            self.at = at;
            return Step::Rests(Rests::Others(end, permit));
        }
        let permit = match (end, permit) {
            (Ok(_), Permit::Live(permit)) => permit,
            (Err(why), permit) => return Step::Rests(Rests::Ended(MoveEnd::Failed(why, permit))),
            // No end of a move's request.
            (Ok(end), permit @ Permit::Spent(_)) => {
                return Step::Rests(Rests::Others(Ok(end), permit));
            }
        };
        let (home, leg, goes_on, permit) = match (at, permit) {
            (At::Retunes { home, leg, goes_on }, Live::Running(permit)) => {
                (home, leg, goes_on, permit)
            }
            (
                At::Closes {
                    on,
                    back,
                    goes_on: GoesOn::Yes,
                },
                Live::Asleep(permit),
            ) => {
                self.at = At::Asleep { permit, on, back };
                return self.go(now);
            }
            (
                At::Wakes {
                    on,
                    goes_on: GoesOn::Yes,
                },
                Live::Running(permit),
            ) => {
                self.at = At::Opens {
                    stands: Stands { permit, on },
                    opens: Opens::Woken,
                };
                return self.go(now);
            }
            // It was given up, or the end is of a radio that is not where the move brought it: its stop follows.
            (_, permit) => return Step::Rests(Rests::Ended(MoveEnd::GivenUp(permit))),
        };
        if goes_on == GoesOn::No {
            return Step::Rests(Rests::Ended(MoveEnd::GivenUp(Live::Running(permit))));
        }
        self.at = match leg {
            // The absence is over already: nothing opens there.
            Leg::There(order) if order.is_over(now) => At::Shuts {
                stands: Stands { permit, on: home },
                leg: Leg::Home,
                closes: Closes::Yes,
            },
            Leg::There(order) => At::Opens {
                stands: Stands { permit, on: home },
                opens: Opens::There(order),
            },
            Leg::Home => At::Opens {
                stands: Stands { permit, on: home },
                opens: Opens::Home,
            },
        };
        self.go(now)
    }
}

impl<'m, 'id, C: Copy> AskShut<'m, 'id, C> {
    /// For whom an open gate is to close.
    pub const fn leaves(&self) -> &Leaves {
        &self.leaves
    }

    /// It was open, and the engine was asked to let the radio leave: whether it closes now.
    pub fn open(self, leaves: Result<(), Stays>) -> Step<'m, 'id, C> {
        let Self { mover, .. } = self;
        let At::Shuts { leg, closes, .. } = &mut mover.at else {
            return Step::Rests(Rests::Until(None));
        };
        match (leaves, leg) {
            (Ok(()), _) => {
                *closes = Closes::Yes;
                Step::Rests(Rests::Until(None))
            }
            (Err(why), Leg::There(_)) => mover.not_begun(NotBegun::Stays(why)),
            // The way home is for the station, as the way there was.
            (Err(_), Leg::Home) => Step::Rests(Rests::Until(None)),
        }
    }

    /// It closes yet, by this move or by somebody else.
    pub fn closing(self) -> Step<'m, 'id, C> {
        let Self { mover, .. } = self;
        Step::Rests(Rests::Until(mover.window_ends()))
    }

    /// It is shut, which `gate` shows: the retune, when the gate closed for this move. One that
    /// somebody else shut is waited for, as long as the move may begin; on the way home it serves. A sleep does not
    /// begin where somebody `waits` for the air by now.
    pub fn shut(self, gate: &ShutGate<'_, 'id>, waits: WhoWaits) -> Step<'m, 'id, C> {
        let Self { mover, now, .. } = self;
        match mem::replace(&mut mover.at, At::Idle) {
            At::Shuts {
                stands,
                leg: Leg::There(order),
                closes: Closes::Yes,
            } if order.is_over(now) => {
                mover.at = At::Opens {
                    stands,
                    opens: Opens::Stayed(NotBegun::Late),
                };
                mover.go(now)
            }
            At::Shuts {
                stands,
                leg: Leg::There(Move::Sleep { .. }),
                closes: Closes::Yes,
            } if waits == WhoWaits::Somebody => {
                mover.at = At::Opens {
                    stands,
                    opens: Opens::Stayed(NotBegun::Wanted),
                };
                mover.go(now)
            }
            At::Shuts {
                stands: Stands { permit, on: home },
                leg: leg @ Leg::Home,
                closes: Closes::Yes | Closes::No,
            }
            | At::Shuts {
                stands: Stands { permit, on: home },
                leg: leg @ Leg::There(_),
                closes: Closes::Yes,
            } => {
                let goes = match &leg {
                    Leg::There(order) => order.goes(),
                    Leg::Home => Goes::To(home),
                };
                let to = match goes {
                    Goes::To(to) => to,
                    Goes::ToSleep { back } => {
                        mover.at = At::Closes {
                            on: home,
                            back,
                            goes_on: GoesOn::Yes,
                        };
                        return Step::Rests(Rests::Asks(Request::close(permit, gate, None)));
                    }
                };
                mover.at = At::Retunes {
                    home,
                    leg,
                    goes_on: GoesOn::Yes,
                };
                // It has no time of its own: the port ends each retune.
                Step::Rests(Rests::Asks(Request::retune(permit, to, gate, None)))
            }
            at @ (At::Shuts { .. }
            | At::Idle
            | At::Retunes { .. }
            | At::Opens { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Asleep { .. }
            | At::Wakes { .. }) => {
                mover.at = at;
                Step::Rests(Rests::Until(mover.window_ends()))
            }
        }
    }
}

impl<C: Copy> Mover<'_, C> {
    /// The first instant at which a move that waits for the gate is too late.
    fn window_ends(&self) -> Option<Instant> {
        match &self.at {
            At::Shuts {
                leg: Leg::There(order),
                closes: Closes::No,
                ..
            } => order.window().not_after.checked_add(LEAST),
            At::Shuts { .. }
            | At::Idle
            | At::Retunes { .. }
            | At::Opens { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Asleep { .. }
            | At::Wakes { .. } => None,
        }
    }
}

impl<'m, 'id, C: Copy> AskSleeps<'m, 'id, C> {
    /// Somebody waits, and the radio is woken; or nobody does, and it sleeps on.
    pub fn answer(self, waits: WhoWaits) -> Step<'m, 'id, C> {
        let Self { mover } = self;
        match (waits, &mover.at) {
            (WhoWaits::Nobody, At::Asleep { back, .. }) => Step::Rests(Rests::Until(Some(*back))),
            (WhoWaits::Somebody | WhoWaits::Nobody, _) => mover.wakes(),
        }
    }
}

impl<'m, 'id, C: Copy> AskOpen<'m, 'id, C> {
    /// It is shut: `opens` opens it as the arrival says, by the proof that the machine lends for the
    /// permit, and tells what the engine told; `None` where the run is over, and then the move is too.
    pub fn shut(
        self,
        opens: impl FnOnce(&Arrival, &LiveRuns<'id>) -> Option<Arrived>,
    ) -> Step<'m, 'id, C> {
        let Self {
            mover,
            arrival,
            now,
        } = self;
        match mem::replace(&mut mover.at, At::Idle) {
            At::Opens {
                stands: Stands { permit, on: home },
                opens: way,
            } => {
                let Some(Arrived { next_beacon }) = opens(&arrival, &permit) else {
                    return Step::Rests(Rests::Ended(MoveEnd::GivenUp(Live::Running(permit))));
                };
                let on = match way {
                    Opens::There(Move::Station { back, .. }) => {
                        mover.at = At::Away { permit, home, back };
                        return Step::Rests(Rests::Away { back });
                    }
                    Opens::There(
                        Move::Home { to, .. }
                        | Move::Widens { to, .. }
                        | Move::Bss(BssMove { to, .. }),
                    ) => to,
                    Opens::Home => home,
                    Opens::Woken | Opens::There(Move::Sleep { .. }) => {
                        let stands = Stands { permit, on: home };
                        return Step::Rests(Rests::Ended(MoveEnd::Slept { open: now, stands }));
                    }
                    Opens::Stayed(why) => {
                        let stands = Stands { permit, on: home };
                        return Step::Rests(Rests::Ended(MoveEnd::NotBegun(why, stands)));
                    }
                };
                Step::Rests(Rests::Ended(MoveEnd::Moved {
                    next_beacon,
                    stands: Stands { permit, on },
                }))
            }
            at @ (At::Idle
            | At::Shuts { .. }
            | At::Retunes { .. }
            | At::Away { .. }
            | At::Closes { .. }
            | At::Asleep { .. }
            | At::Wakes { .. }) => {
                mover.at = at;
                Step::Rests(Rests::Until(None))
            }
        }
    }

    /// It is not: it is asked again at the next turn.
    pub fn later(self) -> Step<'m, 'id, C> {
        Step::Rests(Rests::Until(None))
    }
}
