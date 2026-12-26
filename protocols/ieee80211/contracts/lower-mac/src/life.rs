//! The radio's life: start, retune, stop, retire, release
//! (`design/port-contract-2026-11-16.md`, section 3).
//!
//! ```text
//!             start              a confirmed start        retune (the gate closed)
//!  Stopped ──────────► Starting ───────────────────► Running ◄──────────► Retuning
//!     ▲  ▲                 │ failed: the radio is stopped   │ stop            │ failed
//!     │  └─────────────────┘                                │          RetuneFailed
//!     │                                                     │ stop            │ stop
//!     └──────────────── a confirmed stop ◄────────────── Stopping ◄───────────┘
//! ```
//!
//! Each position is a right: a value of no size, branded with the
//! installation (`'id`), neither `Copy` nor `Clone`. A call that needs a
//! position takes its right, and no call answers an error: a start that
//! fails answers [`Stopped`] beside its [`StartFailure`], a retune that
//! fails answers [`RetuneFailed`], which only a stop leaves, and a stop
//! always ends in [`Stopped`].
//!
//! Only this crate builds a right. A port makes the next one from the one
//! it was given with its [`PortKey`], which the installation's mint gives
//! the port alone ([`PortPools`]); a core holds the rights the machine
//! holds and never the key, so it cannot write a transition the port did
//! not make.

use core::marker::PhantomData;

use oer_protocols_radio_contracts_installation::{PoolBuilder, PoolPath, PoolSet};

use crate::{AmpduRate, PortRate, TransmitGate};

/// The brand of one installation, invariant in `'id`.
type Brand<'id> = PhantomData<fn(&'id ()) -> &'id ()>;

macro_rules! right {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[must_use = "a right is the only way to the call that takes it"]
        #[derive(Debug)]
        pub struct $name<'id> {
            brand: Brand<'id>,
        }
    };
}

right!(
    /// The radio is stopped: what an install, a confirmed stop and a failed
    /// start or retune give, and what a start and a retirement take.
    Stopped
);
right!(
    /// The right to stop the radio, held by the installation machine from
    /// the install to the release.
    StopRight
);
right!(
    /// A start in progress.
    Starting
);
right!(
    /// The radio runs: a confirmed start or retune. The machine's half of a
    /// run, all a stop needs; a retune takes [`LiveRunning`] with it.
    Running
);
right!(
    /// The controller's half of a run: what opens the gate
    /// ([`ShutGate::open`](crate::ShutGate::open)), what lets the data flow, whose
    /// writes of keys, agreements and rules a stopped radio would lose, and what asks anything
    /// of the running radio. A confirmed start or retune gives one beside
    /// [`Running`], and nothing else makes one: a retune takes both, so
    /// while a retune is asked, runs or failed the gate is not opened.
    LiveRunning
);
right!(
    /// A retune in progress.
    Retuning
);
right!(
    /// A retune failed: the radio does not run, and only a stop leaves
    /// it. The data stays as it was, the opening with it.
    RetuneFailed
);
right!(
    /// A stop in progress. It always ends in [`Stopped`].
    Stopping
);
right!(
    /// The units the network held are home: what a retirement takes.
    UnitsHome
);

right!(
    /// The installation is retired: what the engine's end takes.
    Retired
);
right!(
    /// Every room that crossed to the engine is home, and the engine has ended: what a release takes.
    /// The engine makes it of [`Retired`] by its gate, the installation's one
    /// ([`TransmitGate::rooms_home`](crate::TransmitGate::rooms_home)), so nobody releases an
    /// installation over an engine that keeps something of the next.
    RoomsHome
);
right!(
    /// The installation is released: its radio is stopped, its memory home, and no right of it is
    /// left. Its scope returns with it
    /// ([`branded`](oer_protocols_radio_contracts_installation::branded)), and what the port was
    /// made over serves the next.
    Released
);

impl<'id> Retired<'id> {
    /// The engine gave every room back.
    pub(crate) const fn rooms_home(self) -> RoomsHome<'id> {
        let Self { brand } = self;
        RoomsHome { brand }
    }
}

/// Where a stop begins: a start in progress, or an opened radio (running,
/// a retune in progress or failed).
#[must_use = "a stop begins from it"]
#[derive(Debug)]
pub enum StopFrom<'id> {
    /// A start is in progress: nothing is opened.
    Starting(Starting<'id>),
    /// The radio runs.
    Running(Running<'id>),
    /// A retune is in progress.
    Retuning(Retuning<'id>),
    /// A retune failed.
    RetuneFailed(RetuneFailed<'id>),
}

/// The port's authority to make the next right from the one it was given.
/// The installation's mint gives it to the port alone; it is not `Copy`
/// nor `Clone`, and no core holds one.
#[must_use = "the port keeps its key for the whole installation"]
#[derive(Debug)]
pub struct PortKey<'id> {
    brand: Brand<'id>,
}

impl<'id> PortKey<'id> {
    /// A start began.
    pub const fn start(&self, stopped: Stopped<'id>) -> Starting<'id> {
        let Stopped { brand } = stopped;
        Starting { brand }
    }

    /// A start is confirmed: the radio runs, the run's two halves made.
    pub const fn started(&self, starting: Starting<'id>) -> (Running<'id>, LiveRunning<'id>) {
        let Starting { brand } = starting;
        (Running { brand }, LiveRunning { brand })
    }

    /// A start failed: the port stopped what it began, and the radio is
    /// stopped.
    pub const fn start_failed(&self, starting: Starting<'id>) -> Stopped<'id> {
        let Starting { brand } = starting;
        Stopped { brand }
    }

    /// A retune began: both halves of the run end.
    pub const fn retune(&self, running: Running<'id>, live: LiveRunning<'id>) -> Retuning<'id> {
        let Running { brand } = running;
        let LiveRunning { brand: _ } = live;
        Retuning { brand }
    }

    /// A retune is confirmed: the radio runs on the new channel, the run's
    /// two halves made.
    pub const fn retuned(&self, retuning: Retuning<'id>) -> (Running<'id>, LiveRunning<'id>) {
        let Retuning { brand } = retuning;
        (Running { brand }, LiveRunning { brand })
    }

    /// A retune failed: the radio does not run, until a stop.
    pub const fn retune_failed(&self, retuning: Retuning<'id>) -> RetuneFailed<'id> {
        let Retuning { brand } = retuning;
        RetuneFailed { brand }
    }

    /// A stop began, from the position `from` names.
    pub fn stop(&self, from: StopFrom<'id>) -> Stopping<'id> {
        match from {
            StopFrom::Starting(Starting { brand })
            | StopFrom::Running(Running { brand })
            | StopFrom::Retuning(Retuning { brand })
            | StopFrom::RetuneFailed(RetuneFailed { brand }) => Stopping { brand },
        }
    }

    /// A stop is confirmed.
    pub const fn stopped(&self, stopping: Stopping<'id>) -> Stopped<'id> {
        let Stopping { brand } = stopping;
        Stopped { brand }
    }

    /// The network returned every unit it held.
    pub const fn units_home(&self) -> UnitsHome<'id> {
        UnitsHome { brand: PhantomData }
    }

    /// The installation is retired, the network's units home.
    pub fn retire(&self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id> {
        let Stopped { brand } = stopped;
        let UnitsHome { brand: _ } = units;
        Retired { brand }
    }

    /// The installation is released: the engine's last right and the stop's
    /// end here.
    pub const fn release(&self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id> {
        let RoomsHome { brand } = rooms;
        let StopRight { brand: _ } = right;
        Released { brand }
    }
}

/// A port's key, the radio stopped and the stop's right, made without an
/// installation's mint: for the tests of a core that holds rights, never a
/// product build.
#[cfg(any(test, feature = "test-support"))]
pub const fn forge<'id>() -> (PortKey<'id>, Stopped<'id>, StopRight<'id>) {
    (
        PortKey { brand: PhantomData },
        Stopped { brand: PhantomData },
        StopRight { brand: PhantomData },
    )
}

/// An installation of the layout `L` that `install` leaves as it stands, with no release: for the
/// tests, never a product build. A product's ends by its release or never
/// ([`branded`](oer_protocols_radio_contracts_installation::branded)).
#[cfg(any(test, feature = "test-support"))]
pub fn left_as_it_stands<L: crate::Layout, R>(
    install: impl for<'id> AsyncFnOnce(
        oer_protocols_radio_contracts_installation::Mint<'id, PortPools<L>>,
    ) -> R,
) -> impl core::future::Future<Output = R> {
    oer_protocols_radio_contracts_installation::branded::<PortPools<L>, _>(async |mint, _grant| {
        let answer = install(mint).await;
        (Released { brand: PhantomData }, answer)
    })
}

/// Which level a start failed at, in the order they come up. What was observed is in the
/// diagnostic record of the level's owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartFailure {
    /// The radio did not come up: there was no MAC to start.
    Radio,
    /// The MAC did not become ready.
    Mac,
    /// The first channel was not tuned.
    Channel,
}

/// Which level a retune failed at. The radio's own is none of them: it is up while the radio runs,
/// and what fails in it asks for a stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetuneCause {
    /// The MAC did not go quiet: the channel was not touched.
    Mac,
    /// The new channel was not tuned.
    Channel,
}

/// A start's poll.
#[derive(Debug)]
pub enum StartPoll<'id> {
    /// Still in progress: the port wakes its caller when it may go on, which no fact says, or names
    /// the instant ([`PortWake::deadline`](crate::PortWake::deadline)).
    Pending(Starting<'id>),
    /// The radio runs: the machine's half and the controller's.
    Running(Running<'id>, LiveRunning<'id>),
}

/// A start that failed: the port stopped what it began before it
/// answered, and the radio is stopped. What the port saw meanwhile has its answer
/// with it: no fact stands that it needs a stop
/// ([`Facts::needs_stop`](crate::Facts::needs_stop)), and no deadline of that start.
#[derive(Debug)]
pub struct StartFailed<'id> {
    /// The radio's position: stopped.
    pub stopped: Stopped<'id>,
    /// The level it failed at.
    pub cause: StartFailure,
}

/// A retune's poll.
#[derive(Debug)]
pub enum RetunePoll<'id> {
    /// Still in progress: the port wakes its caller when it may go on, which no fact says, or names
    /// the instant ([`PortWake::deadline`](crate::PortWake::deadline)).
    Pending(Retuning<'id>),
    /// The radio runs on the new channel: the machine's half and the
    /// controller's.
    Running(Running<'id>, LiveRunning<'id>),
}

/// A retune that failed: the radio is opened and no longer tuned, and only
/// a stop leaves it.
#[derive(Debug)]
pub struct RetuneFailure<'id> {
    /// The radio's position: a failed retune.
    pub failed: RetuneFailed<'id>,
    /// The level it failed at.
    pub cause: RetuneCause,
}

/// A stop's poll. A stop always ends.
#[derive(Debug)]
pub enum StopPoll<'id> {
    /// Still in progress: the port wakes its caller when it may go on, which no fact says, or names
    /// the instant ([`PortWake::deadline`](crate::PortWake::deadline)).
    Pending(Stopping<'id>),
    /// The radio is stopped.
    Stopped(Stopped<'id>),
}

/// What an installation's mint gives: the port's key, the radio stopped,
/// the stop's right, the rights of its layout (the radio's and its
/// interfaces') and the gate's place, shut. The port keeps the key; the
/// machine takes the radio's life, and the data's holder the layout's rights
/// and the gate.
#[must_use = "an installation's rights each have one holder"]
pub struct Install<'id, D> {
    /// The port's key.
    pub key: PortKey<'id>,
    /// The radio is stopped.
    pub stopped: Stopped<'id>,
    /// The right to stop the radio.
    pub right: StopRight<'id>,
    /// The rights of the layout: the radio's and its interfaces'.
    pub data: D,
    /// The gate's one place, shut: the data is stopped.
    pub gate: TransmitGate<'id>,
}

/// The pool set of an installation of the layout `D`.
pub struct PortPools<D>(PhantomData<fn() -> D>);

/// The seal of the layout's mint ([`Layout::mint`](crate::Layout::mint)):
/// only this crate makes one.
#[derive(Debug)]
pub struct MintSeal(pub(crate) ());

pub(crate) mod sealed {
    /// The layouts, their members and the interface roles of this crate.
    pub trait Sealed {}
}

impl<D: crate::Layout> PoolSet for PortPools<D> {
    type Pools<'id, Path: PoolPath> = Install<'id, D::Rights<'id>>;
    type End<'id> = Released<'id>;

    fn build<'id, Path: PoolPath>(_builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        Install {
            key: PortKey { brand: PhantomData },
            stopped: Stopped { brand: PhantomData },
            right: StopRight { brand: PhantomData },
            data: D::mint(MintSeal(())),
            gate: TransmitGate::shut(),
        }
    }
}

/// What every part of a port names: its capabilities and the layout of
/// the installations it serves. Types alone.
pub trait PortBase<'id> {
    /// The port's capabilities.
    type Caps: crate::Ieee80211Capabilities;
    /// The layout of the installations the port serves: a port serves the
    /// layouts it is implemented for, and another does not build.
    type Layout: crate::Layout;
}

/// The radio's life, as a port gives it (section 3).
pub trait RadioPort<'id>: PortBase<'id> {
    /// The channel a start or a retune is given.
    type Channel: Copy;
    /// Begin a start of the stopped radio on `channel`.
    fn start(
        &mut self,
        stopped: Stopped<'id>,
        channel: Self::Channel,
        now: oer_portable_time_values::Instant,
    ) -> Starting<'id>;

    /// Poll a start.
    ///
    /// # Errors
    ///
    /// The start failed: the radio stopped, and the cause.
    fn poll_start(
        &mut self,
        starting: Starting<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time_values::Instant,
    ) -> Result<StartPoll<'id>, StartFailed<'id>>;

    /// Begin a retune of the running radio to `channel`. The gate is shut
    /// and stays so until the retune's end: `live` came through a request
    /// made under the shut gate, and nothing opens it without one.
    fn retune(
        &mut self,
        running: Running<'id>,
        live: LiveRunning<'id>,
        channel: Self::Channel,
        now: oer_portable_time_values::Instant,
    ) -> Retuning<'id>;

    /// Poll a retune.
    ///
    /// # Errors
    ///
    /// The retune failed: the radio opened and untuned, and the cause.
    fn poll_retune(
        &mut self,
        retuning: Retuning<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time_values::Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>>;

    /// Begin the radio's stop from a start in progress or an opened radio.
    fn stop(&mut self, right: &mut StopRight<'id>, from: StopFrom<'id>) -> Stopping<'id>;

    /// Poll a stop. It always ends in [`Stopped`], with what the hardware
    /// held of every interface ended: its pairwise and group keys, its
    /// receive agreements and its receive rule cleared, the gate shut and
    /// what was on the air ended, every body its chains held given up.
    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time_values::Instant,
    ) -> StopPoll<'id>;

    /// Whether every unit the network held is home, and every transmit buffer that was
    /// lent. A buffer comes back by the engine, which takes the network's answers in
    /// every state of the data: whoever polls this lets it take them first. The units it
    /// takes home are told to no round ([`Round::reclaimed`](crate::Round::reclaimed)): it is
    /// asked as an installation is taken down, behind the last round.
    fn poll_units_home(
        &mut self,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<UnitsHome<'id>>;

    /// Retire the stopped installation, its memory whole. It cannot
    /// refuse. Its stop took every interface down and gave every body it
    /// held up; the data's places stay with their owner and rest.
    fn retire(&mut self, stopped: Stopped<'id>, units: UnitsHome<'id>) -> Retired<'id>;

    /// Release the retired installation, with the stop's right.
    fn release(&mut self, rooms: RoomsHome<'id>, right: StopRight<'id>) -> Released<'id>;
}

/// The rates a port sends on the channel it runs on: what a rate policy and a controller
/// make their rates by. The engine is given checked ones and asks for none.
pub trait PortRates<'id>: PortBase<'id> {
    /// The channel the port runs on.
    fn channel(&self) -> crate::Channel;

    /// The rate, when the port's capabilities send it on its channel: a
    /// check of the caller's value. Only this mints a [`PortRate`], which
    /// holds for the installation.
    fn rate(&self, rate: crate::PhyRate) -> Option<PortRate<'id, Self::Caps>> {
        if <Self::Caps as crate::Ieee80211Capabilities>::CAPS.supports_rate(rate, self.channel()) {
            Some(PortRate::checked(rate))
        } else {
            None
        }
    }

    /// The rate, when the port aggregates at it.
    fn ampdu_rate(&self, rate: PortRate<'id, Self::Caps>) -> Option<AmpduRate<'id, Self::Caps>> {
        AmpduRate::checked(
            rate,
            &<Self::Caps as crate::Ieee80211Capabilities>::CAPS.ampdu,
        )
    }
}
