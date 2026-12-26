//! The machine that walks a move of the radio: the gate shuts, the radio is retuned, the gate opens
//! there, and behind an absence of the station's the same way home.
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
    Announced, Arrival, Arrived, Leaves, Stay, Stays,
};
use oer_protocols_ieee80211_wire::ap::profile::ApChannel;

#[cfg(test)]
mod tests;

use crate::{End, Live, LiveRuns, Permit, Request, Unreached};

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
    /// It moves with our BSS.
    Bss(BssMove<C>),
}

impl<C: Copy> Move<C> {
    const fn to(&self) -> C {
        match self {
            Self::Station { to, .. } | Self::Home { to, .. } => *to,
            Self::Bss(bss) => bss.to,
        }
    }

    const fn window(&self) -> Window {
        match self {
            Self::Station { window, .. } | Self::Home { window, .. } => *window,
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
            Self::Bss(bss) => Leaves::Bss(bss.announced),
        }
    }

    /// Whether an absence is over before it began.
    fn is_over(&self, now: Instant) -> bool {
        match self {
            Self::Station { back, .. } => *back <= now,
            Self::Home { .. } | Self::Bss(_) => false,
        }
    }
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
    /// It was given up on its way: the radio is on either channel, its gate open or not, and serves
    /// nobody. Its stop is to follow.
    GivenUp(LiveRuns<'id>),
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
    /// An absence is to end now: what the station went for is done, or home is wanted.
    Back,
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
    Rests(Rests<'id, C>),
}

/// How a step rests: what is left is another's, or later.
#[must_use = "a retune is to be asked, and an end told"]
#[derive(Debug)]
pub enum Rests<'id, C> {
    /// The installation machine is asked this. The move rests until the request's end.
    Retune(Request<'id, C>),
    /// The station is away, in this stay, and the gate is open there. The move wants its turn at
    /// `back`.
    Away { stay: Stay, back: Instant },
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
    /// It never left.
    Stayed(NotBegun),
}

/// Where the move is. The controller's permit lies in each state but [`At::Idle`] and
/// [`At::Retunes`], whose request has it.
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
            Input::Back => {
                self.back(now);
                self.go(now)
            }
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
        match &self.at {
            At::Idle | At::Retunes { .. } | At::Away { .. } => Step::Rests(Rests::Until(None)),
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
                    Opens::Stayed(_) => Arrival::Stayed,
                };
                Step::Open(AskOpen {
                    mover: self,
                    arrival,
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
            at @ (At::Idle | At::Shuts { .. } | At::Retunes { .. } | At::Opens { .. }) => at,
        };
    }

    /// An absence, under way or ordered, ends now.
    fn back(&mut self, now: Instant) {
        let back = match &mut self.at {
            At::Away { back, .. } => back,
            At::Shuts {
                leg: Leg::There(Move::Station { back, .. }),
                ..
            }
            | At::Retunes {
                leg: Leg::There(Move::Station { back, .. }),
                ..
            }
            | At::Opens {
                opens: Opens::There(Move::Station { back, .. }),
                ..
            } => back,
            At::Idle | At::Shuts { .. } | At::Retunes { .. } | At::Opens { .. } => return,
        };
        *back = now.min(*back);
    }

    /// The move does not begin, or did not.
    fn not_begun(&mut self, why: NotBegun) -> Step<'_, 'id, C> {
        match mem::replace(&mut self.at, At::Idle) {
            At::Shuts { stands, .. } | At::Opens { stands, .. } => {
                Step::Rests(Rests::Ended(MoveEnd::NotBegun(why, stands)))
            }
            at @ (At::Idle | At::Retunes { .. } | At::Away { .. }) => {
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
                Step::Rests(Rests::Ended(MoveEnd::GivenUp(stands.permit)))
            }
            At::Away { permit, .. } => Step::Rests(Rests::Ended(MoveEnd::GivenUp(permit))),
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
        let (home, leg, goes_on) = match mem::replace(&mut self.at, At::Idle) {
            At::Retunes { home, leg, goes_on } => (home, leg, goes_on),
            at @ (At::Idle | At::Shuts { .. } | At::Opens { .. } | At::Away { .. }) => {
                self.at = at;
                return Step::Rests(Rests::Others(end, permit));
            }
        };
        let permit = match (end, permit) {
            (Ok(_), Permit::Live(Live::Running(permit))) => permit,
            (Err(why), permit) => return Step::Rests(Rests::Ended(MoveEnd::Failed(why, permit))),
            // No end of a retune.
            (Ok(end), permit @ (Permit::Live(Live::Stopped(_)) | Permit::Spent(_))) => {
                return Step::Rests(Rests::Others(Ok(end), permit));
            }
        };
        if goes_on == GoesOn::No {
            return Step::Rests(Rests::Ended(MoveEnd::GivenUp(permit)));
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
    /// somebody else shut is waited for, as long as the move may begin; on the way home it serves.
    pub fn shut(self, gate: &ShutGate<'_, 'id>) -> Step<'m, 'id, C> {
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
                stands: Stands { permit, on: home },
                leg: leg @ Leg::Home,
                closes: Closes::Yes | Closes::No,
            }
            | At::Shuts {
                stands: Stands { permit, on: home },
                leg: leg @ Leg::There(_),
                closes: Closes::Yes,
            } => {
                let to = match &leg {
                    Leg::There(order) => order.to(),
                    Leg::Home => home,
                };
                mover.at = At::Retunes {
                    home,
                    leg,
                    goes_on: GoesOn::Yes,
                };
                // It has no time of its own: the port ends each retune.
                Step::Rests(Rests::Retune(Request::retune(permit, to, gate, None)))
            }
            at @ (At::Shuts { .. }
            | At::Idle
            | At::Retunes { .. }
            | At::Opens { .. }
            | At::Away { .. }) => {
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
            | At::Away { .. } => None,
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
        let Self { mover, arrival } = self;
        match mem::replace(&mut mover.at, At::Idle) {
            At::Opens {
                stands: Stands { permit, on: home },
                opens: way,
            } => {
                let Some(Arrived { stay, next_beacon }) = opens(&arrival, &permit) else {
                    return Step::Rests(Rests::Ended(MoveEnd::GivenUp(permit)));
                };
                let on = match way {
                    Opens::There(Move::Station { back, .. }) => {
                        mover.at = At::Away { permit, home, back };
                        return Step::Rests(Rests::Away { stay, back });
                    }
                    Opens::There(Move::Home { to, .. } | Move::Bss(BssMove { to, .. })) => to,
                    Opens::Home => home,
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
            at @ (At::Idle | At::Shuts { .. } | At::Retunes { .. } | At::Away { .. }) => {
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
