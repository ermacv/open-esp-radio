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
//!
//!             close (the gate closed)            wake
//!  Running ─────────────► Closing ───► Asleep ─────────► Waking ───► Running
//!                            │ failed    │ stop             │ failed
//!                       RetuneFailed  Stopping         RetuneFailed
//! ```
//!
//! Each position is a right: a value of no size, branded with the
//! installation (`'id`), neither `Copy` nor `Clone`. A call that needs a
//! position takes its right, and no call answers an error: a start that
//! fails answers [`Stopped`] beside its [`StartFailure`], a retune that
//! fails answers [`RetuneFailed`], which only a stop leaves, as do a close of RF and a
//! waking of it, and a stop always ends in [`Stopped`].
//!
//! Only this crate builds a right. A port makes the next one from the one
//! it was given with its [`PortKey`], which the installation's mint gives
//! the port alone ([`PortPools`]); a core holds the rights the machine
//! holds and never the key, so it cannot write a transition the port did
//! not make.

use core::marker::PhantomData;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use oer_protocols_radio_contracts_installation::{PoolBuilder, PoolPath, PoolSet};

use crate::{AmpduRate, LegacyPortRate, PortRate, TransmitGate};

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
    /// The radio runs: a confirmed start, retune or waking, and nothing else makes one. A stop, a retune and a
    /// close take it. Lent, it is the proof that opens the gate ([`ShutGate::open`](crate::ShutGate::open)) and
    /// lets the data flow, whose writes of keys, agreements and rules a stopped radio would lose.
    Running
);
right!(
    /// A retune in progress.
    Retuning
);
right!(
    /// A retune failed, or a close of RF or a waking of it: the radio does not run, and only a stop leaves
    /// it. The data stays as it was, the opening with it.
    RetuneFailed
);
right!(
    /// RF is being closed, the MAC quiet.
    Closing
);
right!(
    /// The radio sleeps: RF is closed on the channel that it ran on, the MAC is quiet, and the data stays as it was.
    /// It is no [`Running`], so nothing opens the gate: that would send over a closed RF.
    Asleep
);
right!(
    /// RF is being woken.
    Waking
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
/// a retune in progress or failed, asleep or on its way there and back).
#[must_use = "a stop begins from it"]
#[derive(Debug)]
pub enum StopFrom<'id> {
    /// A start is in progress: nothing is opened.
    Starting(Starting<'id>),
    /// The radio runs.
    Running(Running<'id>),
    /// A retune is in progress.
    Retuning(Retuning<'id>),
    /// A retune failed, or a close or a waking.
    RetuneFailed(RetuneFailed<'id>),
    /// RF is being closed.
    Closing(Closing<'id>),
    /// RF is closed.
    Asleep(Asleep<'id>),
    /// RF is being woken.
    Waking(Waking<'id>),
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

    /// A retune began: the run ends.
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

    /// A close of RF began: the run rests.
    pub const fn close(&self, running: Running<'id>) -> Closing<'id> {
        let Running { brand } = running;
        Closing { brand }
    }

    /// A close is confirmed: the radio sleeps.
    pub const fn closed(&self, closing: Closing<'id>) -> Asleep<'id> {
        let Closing { brand } = closing;
        Asleep { brand }
    }

    /// A close failed: the radio does not run, until a stop.
    pub const fn close_failed(&self, closing: Closing<'id>) -> RetuneFailed<'id> {
        let Closing { brand } = closing;
        RetuneFailed { brand }
    }

    /// A waking began.
    pub const fn wake(&self, asleep: Asleep<'id>) -> Waking<'id> {
        let Asleep { brand } = asleep;
        Waking { brand }
    }

    /// A waking is confirmed: the radio runs on the channel that it fell asleep on.
    pub const fn woken(&self, waking: Waking<'id>) -> Running<'id> {
        let Waking { brand } = waking;
        Running { brand }
    }

    /// A waking failed: the radio does not run, until a stop.
    pub const fn wake_failed(&self, waking: Waking<'id>) -> RetuneFailed<'id> {
        let Waking { brand } = waking;
        RetuneFailed { brand }
    }

    /// A stop began, from the position `from` names.
    pub fn stop(&self, from: StopFrom<'id>) -> Stopping<'id> {
        match from {
            StopFrom::Starting(Starting { brand })
            | StopFrom::Running(Running { brand })
            | StopFrom::Retuning(Retuning { brand })
            | StopFrom::RetuneFailed(RetuneFailed { brand })
            | StopFrom::Closing(Closing { brand })
            | StopFrom::Asleep(Asleep { brand })
            | StopFrom::Waking(Waking { brand }) => Stopping { brand },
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

/// Which level a retune failed at, a close of RF or a waking of it. The radio's own is none of them: it is up while the radio runs,
/// and what fails in it asks for a stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetuneCause {
    /// The MAC did not go quiet: the channel was not touched.
    Mac,
    /// The new channel was not tuned.
    Channel,
    /// RF was not closed, or not woken.
    Rf,
}

/// A start's poll.
#[derive(Debug)]
pub enum StartPoll<'id> {
    /// Still in progress: the port asks its caller to run again when it may go on, which no fact says,
    /// as it does for a fact ([`PortWake::poll_facts`](crate::PortWake::poll_facts)), or names the
    /// instant ([`PortWake::deadline`](crate::PortWake::deadline)).
    Pending(Starting<'id>),
    /// The radio runs.
    Running(Running<'id>),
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
    /// Still in progress: the port asks its caller to run again when it may go on, which no fact says,
    /// as it does for a fact ([`PortWake::poll_facts`](crate::PortWake::poll_facts)), or names the
    /// instant ([`PortWake::deadline`](crate::PortWake::deadline)).
    Pending(Retuning<'id>),
    /// The radio runs on the new channel.
    Running(Running<'id>),
}

/// The poll of a close of RF.
#[derive(Debug)]
pub enum ClosePoll<'id> {
    /// Still in progress, as in [`RetunePoll::Pending`].
    Pending(Closing<'id>),
    /// RF is closed.
    Asleep(Asleep<'id>),
}

/// The poll of a waking.
#[derive(Debug)]
pub enum WakePoll<'id> {
    /// Still in progress, as in [`RetunePoll::Pending`].
    Pending(Waking<'id>),
    /// The radio runs again, on the channel that it fell asleep on.
    Running(Running<'id>),
}

/// A retune that failed, or a close or a waking: the radio is opened and no longer tuned, and only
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
    /// Still in progress: the port asks its caller to run again when it may go on, which no fact says,
    /// as it does for a fact ([`PortWake::poll_facts`](crate::PortWake::poll_facts)), or names the
    /// instant ([`PortWake::deadline`](crate::PortWake::deadline)).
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
    /// and stays so until the retune's end: it was asked under the shut gate, and what opens the gate
    /// is `running`, lent.
    fn retune(
        &mut self,
        running: Running<'id>,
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

    /// Begin to close RF under the running radio: its MAC goes quiet and RF off, on the channel that it runs on. The gate
    /// is shut, as for a retune, and nothing opens it before the waking's end, for there is no
    /// [`Running`] till then. The data stays as it is: links, keys, agreements and receive rules.
    fn sleep(
        &mut self,
        running: Running<'id>,
        now: oer_portable_time_values::Instant,
    ) -> Closing<'id>;

    /// Poll the way to sleep.
    ///
    /// # Errors
    ///
    /// The close failed: the radio opened and untuned, and the cause.
    fn poll_sleep(
        &mut self,
        closing: Closing<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time_values::Instant,
    ) -> Result<ClosePoll<'id>, RetuneFailure<'id>>;

    /// Begin to wake RF, on the channel that it was closed on, which the port knows.
    fn wake(&mut self, asleep: Asleep<'id>, now: oer_portable_time_values::Instant) -> Waking<'id>;

    /// Poll a waking.
    ///
    /// # Errors
    ///
    /// The waking failed: the radio opened and untuned, and the cause.
    fn poll_wake(
        &mut self,
        waking: Waking<'id>,
        cx: &mut core::task::Context<'_>,
        now: oer_portable_time_values::Instant,
    ) -> Result<WakePoll<'id>, RetuneFailure<'id>>;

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
    /// lent for a queue. A block is its holder's from one installation to the next, and holds none up. A buffer comes back by the engine, which takes the network's answers in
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

/// The rates a port sends on the channel it runs on: what a controller's frames
/// and the engine, which mints what a peer's rate controller answers, make their rates by.
pub trait PortRates<'id>: PortBase<'id> {
    /// The channel the port runs on.
    fn channel(&self) -> crate::Channel;

    /// Run `call` with the mint of the channel. No rate that it mints leaves the call, and the
    /// channel does not change inside it: a start and a retune, which change it, take a right
    /// ([`Stopped`], [`Running`]) that `call` is not given.
    fn on_channel<R>(
        &mut self,
        call: impl for<'c> FnOnce(&mut Self, &OnChannel<'c, Self::Caps>) -> R,
    ) -> R
    where
        Self: Sized,
    {
        let on = OnChannel::of(self.channel());
        call(self, &on)
    }
}

/// The channel that a port runs on, for the one call `'c` ([`PortRates::on_channel`]): what mints
/// a [`PortRate`], which is of that call and of no other.
pub struct OnChannel<'c, K> {
    channel: crate::Channel,
    /// Of this call alone: neither a longer one nor a shorter.
    call: core::marker::PhantomData<fn(&'c ()) -> &'c ()>,
    capabilities: core::marker::PhantomData<fn(K) -> K>,
}

impl<'c, K: crate::Ieee80211Capabilities> OnChannel<'c, K> {
    const fn of(channel: crate::Channel) -> Self {
        Self {
            channel,
            call: core::marker::PhantomData,
            capabilities: core::marker::PhantomData,
        }
    }

    /// The mint of `channel` for the test `act`, of capabilities that no port stands behind.
    #[cfg(any(test, feature = "test-support"))]
    pub fn model<R>(
        channel: crate::Channel,
        act: impl for<'m> FnOnce(&OnChannel<'m, K>) -> R,
    ) -> R {
        act(&OnChannel::of(channel))
    }

    /// The channel.
    pub const fn channel(&self) -> crate::Channel {
        self.channel
    }

    /// The rate, when the port's capabilities send it on the channel: a check of the caller's
    /// value.
    pub fn rate(&self, rate: crate::PhyRate) -> Option<PortRate<'c, K>> {
        K::CAPS
            .supports_rate(rate, self.channel)
            .then(|| PortRate::checked(rate))
    }

    /// The legacy `rate`: that of a control frame, of a management frame or of a group, which its
    /// BSS says and no channel answers.
    ///
    /// Nothing is refused here, and no other rate goes in its place. A channel could refuse one
    /// for DSSS or CCK outside 2.4 GHz alone, and it is a proof of the build that the port tunes
    /// to 2.4 GHz alone and sends each of these rates there. A port with another band does not build
    /// before it brings its own rule, by the basic rates of a BSS in that band (IEEE Std
    /// 802.11-2024, 10.6.5.4).
    ///
    /// ```compile_fail,E0080
    /// # use oer_protocols_ieee80211_contracts_lower_mac::*;
    /// # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, LegacyRate};
    /// # struct TwoBands;
    /// # impl Ieee80211Capabilities for TwoBands {
    /// #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
    /// #         bands: Band::Ghz2_4.set().union(Band::Ghz5.set()),
    /// #         formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
    /// #         rates: RateSupport {
    /// #             dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
    /// #             ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
    /// #             ht_max_mcs: HtMcs::new(7),
    /// #             ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
    /// #             he_max_mcs: HeMcs::new(9),
    /// #            
    /// #             he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
    /// #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
    /// #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    /// #         },
    /// #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
    /// #         max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
    /// #         station_receive_filters: ReceiveRule::BSS_MEMBER,
    /// #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
    /// #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
    /// #         rx_block_ack_max_window: Some(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>()),
    /// #         rx_amsdu_in_ampdu: true,
    /// #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
    /// #         edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
    /// #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
    /// #     };
    /// # }
    /// fn slowest(on: &OnChannel<'_, TwoBands>) -> LegacyRate {
    ///     on.legacy(LegacyRate::Dsss1M).get()
    /// }
    /// # core::hint::black_box(slowest as fn(&OnChannel<'_, TwoBands>) -> LegacyRate);
    /// ```
    ///
    /// The same port of 2.4 GHz alone builds:
    ///
    /// ```
    /// # use oer_protocols_ieee80211_contracts_lower_mac::*;
    /// # use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs, LegacyRate};
    /// # struct OneBand;
    /// # impl Ieee80211Capabilities for OneBand {
    /// #     const CAPS: LowerMacCapabilities = LowerMacCapabilities {
    /// #         bands: Band::Ghz2_4.set(),
    /// #         formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths { non_ht: Width::Mhz20.set(), ht: Width::Mhz20.set(), he: Width::Mhz20.set() },
    /// #         rates: RateSupport {
    /// #             dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
    /// #             ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
    /// #             ht_max_mcs: HtMcs::new(7),
    /// #             ht_short_guard: oer_protocols_ieee80211_contracts_lower_mac::Width::Mhz20.set(),
    /// #             he_max_mcs: HeMcs::new(9),
    /// #            
    /// #             he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
    /// #             he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
    /// #             spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
    /// #         },
    /// #         ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
    /// #         max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(),
    /// #         station_receive_filters: ReceiveRule::BSS_MEMBER,
    /// #         access_point_receive_filters: ReceiveRule::BSS_MEMBER,
    /// #         rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
    /// #         rx_block_ack_max_window: Some(oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>()),
    /// #         rx_amsdu_in_ampdu: true,
    /// #         edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
    /// #         edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
    /// #         edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(u16::MAX),
    /// #     };
    /// # }
    /// fn slowest(on: &OnChannel<'_, OneBand>) -> LegacyRate {
    ///     on.legacy(LegacyRate::Dsss1M).get()
    /// }
    /// # core::hint::black_box(slowest as fn(&OnChannel<'_, OneBand>) -> LegacyRate);
    /// ```
    pub fn legacy(&self, rate: LegacyRate) -> LegacyPortRate<'c, K> {
        const {
            let capabilities = K::CAPS;
            if !crate::Band::Ghz2_4.set().includes(capabilities.bands) {
                panic!("a legacy rate has no rule for a band but 2.4 GHz");
            }
            let rates = capabilities.rates;
            if !(rates.dsss_cck.is_supported() && rates.ofdm.is_supported()) {
                panic!("the port sends every legacy rate");
            }
            if !capabilities
                .formats
                .non_ht
                .includes(crate::Width::Mhz20.set())
            {
                panic!("the port sends a non-HT PPDU of 20 MHz");
            }
        }
        LegacyPortRate::checked(rate)
    }

    /// The rate, when the port aggregates at it.
    pub fn ampdu_rate(&self, rate: PortRate<'c, K>) -> Option<AmpduRate<'c, K>> {
        AmpduRate::checked(rate, &K::CAPS.ampdu)
    }
}
