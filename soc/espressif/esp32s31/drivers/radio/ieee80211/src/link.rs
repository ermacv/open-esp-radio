//! The link of the port and the radio's session: what the port, on the data's
//! level, asks of the session, on the application's, and the one thing the
//! session tells the port unasked.
//!
//! The session owns the PHY and Wi-Fi's power and clocks; the port owns the
//! MAC while it runs. Read by who needs what, every word between them is a
//! question of the port's or its answer:
//!
//! | The port asks | The session answers | When |
//! |---|---|---|
//! | the MAC ([`NeedsMac`]) | the MAC, its block reset, RF open; or [`NoRadio`] | a start |
//! | a channel | tuned, and the PHY's cap on its powers; or [`TuneFailed`] | the first channel, and each move |
//! | RF closed or woken ([`RfTo`]) | it is; or [`RfFailed`] | a sleep of the radio, its MAC quiet |
//! | the halted MAC's reset | the MAC at its reset, which is the reset's proof | every stop of a MAC whose core was open |
//! | the MAC is home, and how its run ended ([`Home`]) | noted | the end of every run |
//!
//! Each question has a place of its own, an exchange, so neither side has an
//! arm for an answer or a question of another kind; and asking spends the
//! asking end until the answer. What crosses is a datum: the MAC as a part at
//! rest, a channel, a power.
//!
//! **A stop needed** ([`NeedStop`]): the PHY failed under a MAC that runs. With it
//! goes what failed, `F`, which is the session's to name and the port's record alone: nothing
//! is decided by it. The port empties it when it
//! asks for the MAC, since what lies there then is an ended run's; the session
//! raises it only between the MAC's lending and its halt.

use core::task::{Context, Poll};

use crate::client::{HaltedMac, MacAtRest, ResetMac};
use crate::places::MacPlaces;
use oer_portable_machine_mmio::ChipPlaces;
use oer_portable_memory_hand_over::exchange::{Answering, Asked, Asking, Exchange, LetGo};
use oer_portable_memory_hand_over::{AffineSpscQueue, AffineSpscReceiver, AffineSpscSender};
use oer_portable_memory_hand_over::{AtomicWaker, QueueNotify};
use oer_protocols_ieee80211_wire::channel::Ghz2_4Channel;
use oer_protocols_radio_regulatory::QuarterDbm;

/// The port's question for its MAC: a run is to begin.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NeedsMac;

/// Why the session has no MAC to lend. Where it is what of the PHY failed, the PHY is down
/// after it, and what was observed is in the PHY's record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoRadio {
    /// Its registration.
    Registration,
    /// RF's wake.
    Wake,
    /// The tracking pass that was due before the run.
    Tracking,
    /// The session's run was let go by the application while the port waited for it: nothing began.
    LetGo,
}

/// The channel was not tuned. The PHY offers nothing more: the port ends the
/// run, and the PHY goes down after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TuneFailed;

/// Where the port wants RF under its quiet MAC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RfTo {
    /// Closed. Nothing else is asked until it is to be woken, but the halted MAC's reset.
    Close,
    /// Open again. The port asks its channel behind it.
    Wake,
}

/// RF was not closed or not woken. As [`TuneFailed`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfFailed;

/// The MAC at rest, home from its run, and how that run ended for the port.
#[must_use = "the MAC goes home to the session"]
pub enum Home<M: MacPlaces = ChipPlaces> {
    /// The run ended by its stop, or by what the session itself told the port. The PHY stays
    /// registered, unless it failed.
    Ended(MacAtRest<M>),
    /// The start failed at the MAC: it did not become ready. The level above it ends with it, so the
    /// session takes the PHY's registration down, each time, and the next start is as the first.
    NotReady(MacAtRest<M>),
}

/// The answer to the port's question for its MAC.
pub type Lent<M = ChipPlaces> = Result<ResetMac<M>, NoRadio>;
/// The answer to a channel: tuned, with the cap that the PHY puts on every power there, where it puts
/// one.
pub type Tuned = Result<Option<QuarterDbm>, TuneFailed>;
/// The answer to an [`RfTo`].
pub type RfGone = Result<(), RfFailed>;
/// The answer to a halted MAC.
pub type Reset<M = ChipPlaces> = ResetMac<M>;

/// The link's places, `N` the notify of the port's task: a pend of its level's
/// line. The session's end wakes through an ordinary waker, from above. The
/// composition places it once and splits it once.
pub struct Link<N, F, M: MacPlaces = ChipPlaces> {
    mac: Exchange<NeedsMac, Lent<M>, AtomicWaker, N>,
    channel: Exchange<Ghz2_4Channel, Tuned, AtomicWaker, N>,
    rf: Exchange<RfTo, RfGone, AtomicWaker, N>,
    reset: Exchange<HaltedMac<M>, Reset<M>, AtomicWaker, N>,
    home: Exchange<Home<M>, (), AtomicWaker, N>,
    failed: AffineSpscQueue<F, 1>,
    port: N,
}

impl<N: QueueNotify, F, M: MacPlaces> Link<N, F, M> {
    /// The link, `port` making each notify of the port's task.
    pub fn new(port: impl Fn() -> N) -> Self {
        Self {
            mac: Exchange::with_notifies(AtomicWaker::new(), port()),
            channel: Exchange::with_notifies(AtomicWaker::new(), port()),
            rf: Exchange::with_notifies(AtomicWaker::new(), port()),
            reset: Exchange::with_notifies(AtomicWaker::new(), port()),
            home: Exchange::with_notifies(AtomicWaker::new(), port()),
            failed: AffineSpscQueue::new(),
            port: port(),
        }
    }

    /// The port's ends and the session's.
    pub fn split(&'static mut self) -> (PortLink<N, F, M>, SessionLink<N, F, M>) {
        let Self {
            mac,
            channel,
            rf,
            reset,
            home,
            failed,
            port,
        } = self;
        let (ask_mac, mac) = mac.split();
        let (ask_channel, channel) = channel.split();
        let (ask_rf, rf) = rf.split();
        let (ask_reset, reset) = reset.split();
        let (ask_home, home) = home.split();
        let (raise, failed) = failed.split();
        (
            PortLink {
                mac: ask_mac,
                channel: ask_channel,
                rf: ask_rf,
                reset: ask_reset,
                home: ask_home,
                stop: StopNeeded { failed },
            },
            SessionLink {
                mac,
                run: RunLink {
                    channel,
                    rf,
                    reset,
                    home,
                    stop: NeedStop { raise, port },
                },
            },
        )
    }
}

/// The port's end of question `Q`, answered `A`.
pub type Ask<Q, A, N> = Asking<'static, Q, A, AtomicWaker, N>;
/// The port's end while question `Q` is in work.
pub(crate) type InWork<Q, A, N> = Asked<'static, Q, A, AtomicWaker, N>;
/// The session's end of question `Q`, answered `A`.
pub type Answers<Q, A, N> = Answering<'static, Q, A, AtomicWaker, N>;

/// A question whose words may be said again, in its place: asked once, and then waited for. The place
/// alone knows which of the two it is, so whoever wants the answer says the question and no more.
pub(crate) struct Question<Q: 'static, A: 'static, N: 'static> {
    end: End<Q, A, N>,
}

/// The asking end, as [`Question`] has it.
enum End<Q: 'static, A: 'static, N: 'static> {
    /// Nothing is asked.
    Free(Ask<Q, A, N>),
    /// The answer is waited for.
    Asked(InWork<Q, A, N>),
    /// A call of this place has it. A poll gives the end away through `&mut self`, and puts it back
    /// before it returns.
    Taken,
}

impl<Q: Copy, A, N: QueueNotify> Question<Q, A, N> {
    const fn of(ask: Ask<Q, A, N>) -> Self {
        Self {
            end: End::Free(ask),
        }
    }

    /// The answer to `question`, once it is there: the port's task is pended for it. It is asked where
    /// it is not in work. `None`: the session's run was let go with it.
    pub(crate) fn poll(&mut self, question: Q, cx: &mut Context<'_>) -> Poll<Option<A>> {
        let asked = match core::mem::replace(&mut self.end, End::Taken) {
            End::Free(end) => end.ask(question),
            End::Asked(asked) => asked,
            // Nobody sees it: this call alone takes the end, and puts it back.
            End::Taken => return Poll::Pending,
        };
        match asked.poll(cx) {
            Ok((came, end)) => {
                self.end = End::Free(end);
                Poll::Ready(came.ok())
            }
            Err(asked) => {
                self.end = End::Asked(asked);
                Poll::Pending
            }
        }
    }
}

/// An answer, and the end that asks the next question.
type Served<Q, A, N> = (A, Ask<Q, A, N>);

/// The answer to a question that carries the MAC, once it is there. Let go with it, the session gives the
/// MAC back, and it is asked for anew: nobody but the session resets it and has it home.
///
/// It is asked again once in a poll: the port runs above the session, which lets nothing go
/// meanwhile. An end that is gone answers no more, and wakes nobody.
///
/// # Errors
///
/// No answer yet: the question is in work.
pub(crate) fn poll_served<Q, A, N: QueueNotify>(
    asked: InWork<Q, A, N>,
    cx: &mut Context<'_>,
) -> Result<Served<Q, A, N>, InWork<Q, A, N>> {
    let (question, end) = match asked.poll(cx)? {
        (Ok(answer), end) => return Ok((answer, end)),
        (Err(LetGo(question)), end) => (question, end),
    };
    match end.ask(question).poll(cx)? {
        (Ok(answer), end) => Ok((answer, end)),
        (Err(LetGo(question)), end) => Err(end.ask(question)),
    }
}

/// The port's three questions of a run that goes on, each in its place.
pub(crate) struct Questions<N: 'static, M: MacPlaces + 'static> {
    pub(crate) mac: Question<NeedsMac, Lent<M>, N>,
    pub(crate) channel: Question<Ghz2_4Channel, Tuned, N>,
    pub(crate) rf: Question<RfTo, RfGone, N>,
}

/// The way of the MAC back to the session: its two questions, nothing of them in work. Each takes the
/// MAC with it, so the state that has the MAC has them, and the one that waits for an answer has the
/// asked end in its place.
pub(crate) struct WayHome<N: 'static, M: MacPlaces + 'static> {
    pub(crate) reset: Ask<HaltedMac<M>, Reset<M>, N>,
    pub(crate) home: Ask<Home<M>, (), N>,
}

impl<N: QueueNotify, F, M: MacPlaces> PortLink<N, F, M> {
    /// The questions in their places, the way home, and the session's word that a stop is needed.
    pub(crate) const fn questions(self) -> (Questions<N, M>, WayHome<N, M>, StopNeeded<F>) {
        let Self {
            mac,
            channel,
            rf,
            reset,
            home,
            stop,
        } = self;
        let questions = Questions {
            mac: Question::of(mac),
            channel: Question::of(channel),
            rf: Question::of(rf),
        };
        (questions, WayHome { reset, home }, stop)
    }
}

/// The port's ends of the link.
#[must_use = "the port asks the session through them alone"]
pub struct PortLink<N: 'static, F: 'static, M: MacPlaces + 'static = ChipPlaces> {
    /// For the MAC.
    pub mac: Ask<NeedsMac, Lent<M>, N>,
    /// For a channel, the MAC quiet or its core not open yet.
    pub channel: Ask<Ghz2_4Channel, Tuned, N>,
    /// For RF closed or woken, the MAC quiet.
    pub rf: Ask<RfTo, RfGone, N>,
    /// For the halted MAC's reset.
    pub reset: Ask<HaltedMac<M>, Reset<M>, N>,
    /// The MAC back at rest.
    pub home: Ask<Home<M>, (), N>,
    /// Whether the session needs a stop.
    pub stop: StopNeeded<F>,
}

/// The port's end of the session's indication.
pub struct StopNeeded<F: 'static> {
    failed: AffineSpscReceiver<'static, F, 1>,
}

impl<F> StopNeeded<F> {
    /// Over its place's end.
    #[cfg(test)]
    pub(crate) const fn of(failed: AffineSpscReceiver<'static, F, 1>) -> Self {
        Self { failed }
    }

    /// Empty it for a run that begins: what lies there is an ended run's.
    pub fn begin(&mut self) {
        self.take();
    }

    /// The stop the session needs, once: what failed, when it was raised since the
    /// last look. The port's task is notified by its raise.
    pub fn take(&mut self) -> Option<F> {
        self.failed.try_receive().ok()
    }
}

/// The session's ends of the link.
pub struct SessionLink<N: QueueNotify + 'static, F: 'static, M: MacPlaces + 'static = ChipPlaces> {
    /// The port's question for its MAC.
    pub mac: Answers<NeedsMac, Lent<M>, N>,
    /// What the port asks while it has it.
    pub run: RunLink<N, F, M>,
}

/// The session's ends of the link for one run.
pub struct RunLink<N: QueueNotify + 'static, F: 'static, M: MacPlaces + 'static = ChipPlaces> {
    /// A channel.
    pub channel: Answers<Ghz2_4Channel, Tuned, N>,
    /// RF closed or woken.
    pub rf: Answers<RfTo, RfGone, N>,
    /// A halted MAC.
    pub reset: Answers<HaltedMac<M>, Reset<M>, N>,
    /// The MAC, home.
    pub home: Answers<Home<M>, (), N>,
    /// The session's indication.
    pub stop: NeedStop<N, F>,
}

/// The session's end of its indication.
pub struct NeedStop<N: 'static, F: 'static> {
    raise: AffineSpscSender<'static, F, 1>,
    port: &'static N,
}

impl<N: QueueNotify, F> NeedStop<N, F> {
    /// Tell the port that its run is to stop, for `failed`, and notify its task. Where an earlier failure lies there
    /// unread, that one is told: the stop is one.
    pub fn raise(&mut self, failed: F) {
        if let Ok(permit) = self.raise.try_reserve() {
            permit.send(failed);
        }
        self.port.notify();
    }
}

#[cfg(test)]
mod tests;
