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
//! A confirmed start gives the port's opening ([`RadioPort::Opened`]),
//! which the data's start takes; a stop of an opened radio takes what the
//! data's stop gave back ([`RadioPort::Closing`]). Neither is read by the
//! life.
//!
//! Only this crate builds a right. A port makes the next one from the one
//! it was given with its [`PortKey`], which the installation's mint gives
//! the port alone ([`PortPools`]); a core holds the rights the machine
//! holds and never the key, so it cannot write a transition the port did
//! not make.

use core::marker::PhantomData;

use oer_protocols_radio_port::{PoolBuilder, PoolPath, PoolSet, Root};

use crate::{AmpduRate, GateClosed, PortRate};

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
    /// The radio runs: a confirmed start or retune.
    Running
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
    /// The units the network held are home: the receive half of
    /// [`MemoryWhole`].
    UnitsHome
);

/// The port's memory is whole, both directions: every receive unit the
/// network held is home, and the transmit memory's circulation is reunited
/// (every buffer back, its four ends given up). What a retirement takes.
#[must_use = "a retirement takes it"]
#[derive(Debug)]
pub struct MemoryWhole<'id> {
    units: UnitsHome<'id>,
    _transmit: oer_portable_hand_over::Whole<'id>,
}

impl<'id> MemoryWhole<'id> {
    /// The two halves, each its own proof: it cannot refuse.
    pub const fn new(units: UnitsHome<'id>, transmit: oer_portable_hand_over::Whole<'id>) -> Self {
        Self {
            units,
            _transmit: transmit,
        }
    }
}
right!(
    /// The installation is retired: what a release takes.
    Retired
);

/// Where a stop begins: a start in progress, or an opened radio (running,
/// a retune in progress or failed) with `K`, what the data's stop gave
/// back of its opening.
#[must_use = "a stop begins from it"]
#[derive(Debug)]
pub enum StopFrom<'id, K> {
    /// A start is in progress: nothing is opened.
    Starting(Starting<'id>),
    /// The radio runs.
    Running(Running<'id>, K),
    /// A retune is in progress.
    Retuning(Retuning<'id>, K),
    /// A retune failed.
    RetuneFailed(RetuneFailed<'id>, K),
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

    /// A start is confirmed: the radio runs.
    pub const fn started(&self, starting: Starting<'id>) -> Running<'id> {
        let Starting { brand } = starting;
        Running { brand }
    }

    /// A start failed: the port stopped what it began, and the radio is
    /// stopped.
    pub const fn start_failed(&self, starting: Starting<'id>) -> Stopped<'id> {
        let Starting { brand } = starting;
        Stopped { brand }
    }

    /// A retune began, under the closed gate.
    pub const fn retune(&self, running: Running<'id>) -> Retuning<'id> {
        let Running { brand } = running;
        Retuning { brand }
    }

    /// A retune is confirmed: the radio runs on the new channel.
    pub const fn retuned(&self, retuning: Retuning<'id>) -> Running<'id> {
        let Retuning { brand } = retuning;
        Running { brand }
    }

    /// A retune failed: the radio does not run, until a stop.
    pub const fn retune_failed(&self, retuning: Retuning<'id>) -> RetuneFailed<'id> {
        let Retuning { brand } = retuning;
        RetuneFailed { brand }
    }

    /// A stop began, from the position `from` names; what it carries of
    /// an opening is the port's, given back here.
    pub fn stop<K>(&self, from: StopFrom<'id, K>) -> (Stopping<'id>, Option<K>) {
        match from {
            StopFrom::Starting(Starting { brand }) => (Stopping { brand }, None),
            StopFrom::Running(Running { brand }, closing)
            | StopFrom::Retuning(Retuning { brand }, closing)
            | StopFrom::RetuneFailed(RetuneFailed { brand }, closing) => {
                (Stopping { brand }, Some(closing))
            }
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

    /// The installation is retired, its memory whole.
    pub fn retire(&self, stopped: Stopped<'id>, memory: MemoryWhole<'id>) -> Retired<'id> {
        let Stopped { brand } = stopped;
        let MemoryWhole {
            units: UnitsHome { brand: _ },
            _transmit: _,
        } = memory;
        Retired { brand }
    }

    /// The installation is released: the retirement's and the stop's
    /// rights end here.
    pub const fn release(&self, retired: Retired<'id>, right: StopRight<'id>) {
        let Retired { brand: _ } = retired;
        let StopRight { brand: _ } = right;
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

/// Why a start or a retune did not make the radio run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartFailure {
    /// The PHY's step failed: the channel was not tuned.
    Phy,
    /// The MAC did not become ready (its cold handshake).
    MacReadiness,
    /// The start did not end within its bound.
    Bound,
}

/// A start's poll; `O` is the port's opening.
#[derive(Debug)]
pub enum StartPoll<'id, O> {
    /// Still in progress; the port's facts wake.
    Pending(Starting<'id>),
    /// The radio runs, and its opening, which the data's start takes.
    Running(Running<'id>, O),
}

/// A start that failed: the port stopped what it began before it
/// answered, and the radio is stopped.
#[derive(Debug)]
pub struct StartFailed<'id> {
    /// The radio's position: stopped.
    pub stopped: Stopped<'id>,
    /// Why the start failed.
    pub cause: StartFailure,
}

/// A retune's poll.
#[derive(Debug)]
pub enum RetunePoll<'id> {
    /// Still in progress; the port's facts wake.
    Pending(Retuning<'id>),
    /// The radio runs on the new channel.
    Running(Running<'id>),
}

/// A retune that failed: the radio is opened and no longer tuned, and only
/// a stop leaves it.
#[derive(Debug)]
pub struct RetuneFailure<'id> {
    /// The radio's position: a failed retune.
    pub failed: RetuneFailed<'id>,
    /// Why the retune failed.
    pub cause: StartFailure,
}

/// A stop's poll. A stop always ends.
#[derive(Debug)]
pub enum StopPoll<'id> {
    /// Still in progress; the port's facts wake.
    Pending(Stopping<'id>),
    /// The radio is stopped.
    Stopped(Stopped<'id>),
}

/// What an installation's mint gives: the port's key, the radio stopped,
/// the stop's right, the rights of its layout (the radio's and its
/// interfaces') and the closed gate. The port keeps the key; the machine
/// takes the radio's life, the data's holder the layout's rights, and the
/// gate goes to the radio's controller.
#[must_use = "an installation's rights each have one holder"]
pub struct Install<'id, D, Path: PoolPath = Root<oer_protocols_radio_port::LocalId<'id>>> {
    /// The port's key.
    pub key: PortKey<'id>,
    /// The radio is stopped.
    pub stopped: Stopped<'id>,
    /// The right to stop the radio.
    pub right: StopRight<'id>,
    /// The rights of the layout: the radio's and its interfaces'.
    pub data: D,
    /// The gate, closed: the data is stopped.
    pub gate: GateClosed<'id, Path>,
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
    type Pools<'id, Path: PoolPath> = Install<'id, D::Rights<'id>, Path>;

    fn build<'id, Path: PoolPath>(builder: PoolBuilder<'id, Path>) -> Self::Pools<'id, Path> {
        let gate = crate::types::closed_gate(builder);
        Install {
            key: PortKey { brand: PhantomData },
            stopped: Stopped { brand: PhantomData },
            right: StopRight { brand: PhantomData },
            data: D::mint(MintSeal(())),
            gate,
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
    /// What a release gives back: the hardware the installation held.
    type Released<'a>
    where
        Self: 'a;
    /// What a confirmed start gives beside the running radio: the data's
    /// start takes it ([`DataPlanePort::lend`](crate::DataPlanePort::lend)).
    type Opened;
    /// What a stop of an opened radio takes: the data's stop gives it
    /// ([`DataPlanePort::close`](crate::DataPlanePort::close)).
    type Closing;

    /// Begin a start of the stopped radio on `channel`.
    fn start(
        &mut self,
        stopped: Stopped<'id>,
        channel: Self::Channel,
        now: oer_portable_time::Instant,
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
        now: oer_portable_time::Instant,
    ) -> Result<StartPoll<'id, Self::Opened>, StartFailed<'id>>;

    /// Begin a retune of the running radio to `channel`, under the
    /// installation's closed gate.
    fn retune(
        &mut self,
        running: Running<'id>,
        channel: Self::Channel,
        gate: &GateClosed<'id>,
        now: oer_portable_time::Instant,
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
        now: oer_portable_time::Instant,
    ) -> Result<RetunePoll<'id>, RetuneFailure<'id>>;

    /// Begin the radio's stop from a start in progress or an opened radio.
    fn stop(
        &mut self,
        right: &mut StopRight<'id>,
        from: StopFrom<'id, Self::Closing>,
    ) -> Stopping<'id>;

    /// Poll a stop. It always ends in [`Stopped`], with what the hardware
    /// held of every interface ended: its pairwise and group keys, its
    /// receive agreements and its receive rule cleared, the gate shut and
    /// what was on the air ended, every body its chains held given up.
    fn poll_stop(
        &mut self,
        stopping: Stopping<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time::Instant,
    ) -> StopPoll<'id>;

    /// Whether every unit the network held is home.
    fn poll_units_home(
        &mut self,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<UnitsHome<'id>>;

    /// Retire the stopped installation, its memory whole. It cannot
    /// refuse. Its stop took every interface down and gave every body it
    /// held up; the data's places stay with their owner and rest.
    fn retire(&mut self, stopped: Stopped<'id>, memory: MemoryWhole<'id>) -> Retired<'id>;

    /// Release the retired installation, with the stop's right.
    fn release(&mut self, retired: Retired<'id>, right: StopRight<'id>) -> Self::Released<'_>;

    /// The channel the port runs on.
    fn channel(&self) -> crate::Channel;

    /// What the port aggregates.
    fn ampdu_capabilities(&self) -> crate::AmpduCapabilities;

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
        let capabilities = self.ampdu_capabilities();
        (capabilities
            .formats
            .contains(crate::PhyFormat::of_rate(rate.get()))
            && capabilities.max_length.at(rate.get()).is_ok())
        .then(|| AmpduRate::checked(rate))
    }
}
