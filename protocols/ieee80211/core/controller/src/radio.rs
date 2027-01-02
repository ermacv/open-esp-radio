//! What the controller knows of the radio, by the ends that its lane brought, and where the lane's two
//! tickets are.

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;
use oer_protocols_ieee80211_core_installation::keeper::{
    NotMoved, RadioAnswer, RadioCommand, RadioEnded, RadioTickets,
};
use oer_protocols_ieee80211_core_installation::mover::Move;
use oer_protocols_ieee80211_core_installation::{Network, Unreached};

use crate::AllHome;

/// The radio, over tickets `T` and the channels `C` that an arbiter speaks of.
pub(crate) enum Radio<T, C> {
    /// It is stopped, and both tickets are here: it may be asked to run or to be released.
    Off(RadioTickets<T>),
    /// It was asked to run on this channel.
    Starts(C),
    /// That run came to nothing, whose reason follows.
    StartFails { runs: T },
    /// It runs, and nothing is asked of it.
    Runs { asks: T },
    /// It runs, and a move is out.
    Moves,
    /// It was asked to stop.
    Halts,
    /// The run is over. The roles are told of it behind every other end that was read with it
    /// ([`Self::fell`]).
    Falls {
        runs: T,
        asks: Asks<T>,
        by: ArbiterEnd,
    },
    /// They were told, and what was asked of the run ends yet.
    Fallen { runs: T },
    /// It was asked to be released.
    Releases { runs: T },
    /// The installation is released.
    Released(RadioTickets<T>),
    /// Its tickets went back to who gave them.
    Gone,
}

/// Where the ticket of what is asked is, of a run that is over.
pub(crate) enum Asks<T> {
    Home(T),
    /// With what was asked of the run, whose end follows.
    Out,
}

/// What an end of the radio's means for who runs on it.
pub(crate) enum Heard<C> {
    Nothing,
    /// The radio runs on this channel.
    Started(C),
    NotStarted(Unreached),
    /// The move came to its end, or did not begin.
    Moved,
    /// The radio slept, and its gate was open again at this instant.
    Woke(Instant),
    NotBegun,
}

impl<T, C: Copy> Radio<T, C> {
    /// Take the state out for one step, which puts the next.
    fn out(&mut self) -> Self {
        core::mem::replace(self, Self::Gone)
    }

    /// Take the next end of the lane.
    pub(crate) fn hear(&mut self, ended: RadioEnded<T>) -> Heard<C> {
        let (next, heard) = match ended {
            RadioEnded::RunOver(runs) => (self.out().over(runs), Heard::Nothing),
            RadioEnded::Answer(asks, answer) => self.out().answered(asks, answer),
        };
        *self = next;
        heard
    }

    fn over(self, runs: T) -> Self {
        let falls = |runs, asks, by| Self::Falls { runs, asks, by };
        match self {
            Self::Starts(_) => Self::StartFails { runs },
            Self::Runs { asks } => falls(runs, Asks::Home(asks), ArbiterEnd::PortFailed),
            Self::Moves => falls(runs, Asks::Out, ArbiterEnd::PortFailed),
            Self::Halts => falls(runs, Asks::Out, ArbiterEnd::Stopped),
            // The run's ticket is here: it is no second one.
            other @ (Self::Off(_)
            | Self::StartFails { .. }
            | Self::Falls { .. }
            | Self::Fallen { .. }
            | Self::Releases { .. }
            | Self::Released(_)
            | Self::Gone) => other,
        }
    }

    fn answered(self, asks: T, answer: RadioAnswer) -> (Self, Heard<C>) {
        match (self, answer) {
            (Self::Starts(on), RadioAnswer::Started) => (Self::Runs { asks }, Heard::Started(on)),
            (Self::StartFails { runs }, RadioAnswer::NotStarted(why)) => (
                Self::Off(RadioTickets { asks, runs }),
                Heard::NotStarted(why),
            ),
            (Self::Moves, RadioAnswer::Moved { .. }) => (Self::Runs { asks }, Heard::Moved),
            (Self::Moves, RadioAnswer::Slept { open }) => (Self::Runs { asks }, Heard::Woke(open)),
            (Self::Moves, RadioAnswer::NotMoved(NotMoved::Stays(_))) => {
                (Self::Runs { asks }, Heard::NotBegun)
            }
            (Self::Falls { runs, by, .. }, _) => {
                let asks = Asks::Home(asks);
                (Self::Falls { runs, asks, by }, Heard::Nothing)
            }
            (Self::Fallen { runs }, _) => (Self::Off(RadioTickets { asks, runs }), Heard::Nothing),
            (Self::Releases { runs }, _) => {
                (Self::Released(RadioTickets { asks, runs }), Heard::Nothing)
            }
            // Its ticket is here: nothing else is asked of the radio, so no other end comes.
            (other, _) => (other, Heard::Nothing),
        }
    }

    /// The run is over and the roles do not know it yet: who ended it. They are told now.
    pub(crate) fn fell(&mut self) -> Option<ArbiterEnd> {
        match self.out() {
            Self::Falls { runs, asks, by } => {
                *self = match asks {
                    Asks::Home(asks) => Self::Off(RadioTickets { asks, runs }),
                    Asks::Out => Self::Fallen { runs },
                };
                Some(by)
            }
            other => {
                *self = other;
                None
            }
        }
    }

    pub(crate) const fn is_off(&self) -> bool {
        matches!(self, Self::Off(_))
    }

    pub(crate) const fn is_released(&self) -> bool {
        matches!(self, Self::Released(_))
    }

    /// Whether the radio serves the roles.
    pub(crate) const fn serves(&self) -> bool {
        matches!(self, Self::Runs { .. } | Self::Moves)
    }

    /// Ask a stopped radio to run on `on`, the port's `channel`.
    pub(crate) fn run<P>(&mut self, on: C, channel: P) -> Option<RadioCommand<T, P>> {
        match self.out() {
            Self::Off(RadioTickets { asks, runs }) => {
                *self = Self::Starts(on);
                Some(RadioCommand::Run {
                    asks,
                    runs,
                    on: channel,
                })
            }
            other => {
                *self = other;
                None
            }
        }
    }

    /// Ask a running one of which nothing else is asked for the move `order`.
    pub(crate) fn moves<P>(&mut self, order: Move<P>) -> Option<RadioCommand<T, P>> {
        self.asks(Self::Moves, |asks| RadioCommand::Move(asks, order))
    }

    /// The same, to stop.
    pub(crate) fn halt<P>(&mut self) -> Option<RadioCommand<T, P>> {
        self.asks(Self::Halts, RadioCommand::Halt)
    }

    fn asks<P>(
        &mut self,
        next: Self,
        command: impl FnOnce(T) -> RadioCommand<T, P>,
    ) -> Option<RadioCommand<T, P>> {
        match self.out() {
            Self::Runs { asks } => {
                *self = next;
                Some(command(asks))
            }
            other => {
                *self = other;
                None
            }
        }
    }

    /// Ask a stopped one to be released, its network told to stop first. Nothing is asked behind this.
    pub(crate) fn release<P>(&mut self, _: AllHome) -> Option<RadioCommand<T, P>> {
        match self.out() {
            Self::Off(RadioTickets { asks, runs }) => {
                *self = Self::Releases { runs };
                Some(RadioCommand::Release(asks, Network::Stops))
            }
            other => {
                *self = other;
                None
            }
        }
    }

    /// The tickets of a released one, once.
    pub(crate) fn gives(&mut self) -> Option<RadioTickets<T>> {
        match self.out() {
            Self::Released(tickets) => Some(tickets),
            other => {
                *self = other;
                None
            }
        }
    }
}
