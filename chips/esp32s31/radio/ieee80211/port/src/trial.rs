//! TRIAL (tasks/701, the third trial, not for merge): the port of one
//! transmit queue over the HAL's queue device and the arena's linked
//! descriptors. The port holds the device and the links, lent; its tools
//! lend the MAC, the links, the arena and the program the transitions use.
//! The port keeps no state of the queue. A detach the hardware did not let
//! go is its indication to the core that owns the port's life, with the
//! observation in the port's diagnostic record.

use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxAirNow, TxDescriptorsKey, TxEnded, TxFrameEnd, TxFree, TxLaid, TxLinks, TxNextEmpty,
    TxNextNow, TxNextReady, TxOnAir, TxPosition, TxPrefix, TxQueueDevice, TxSettlement, lay_out,
};
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{TxHoldRefused, TxMpdu};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacPlacement, MacTxDetachStuck, MacTxProgram,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxQueue;
use oer_portable_bounded::Index;
use oer_portable_hand_over::LatchRaise;
use oer_portable_memory::arena::{Arena, Handle};
use oer_protocols_ieee80211_contracts_port::data::FrameSet;
use oer_protocols_ieee80211_contracts_port::trial::{
    AirNow, CHAIN, EmptyNext, EndedChain, FrameAt, FreeAir, NextNow, OnAirChain, OneQueuePort,
    Position, QueueNow, QueueOf, Settled,
};

use crate::{Indicated, Indication};

/// What the hardware last showed that it must not do: the port's
/// diagnostic record, written by assignment and read by no decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    /// Nothing.
    Nothing,
    /// A detach found the queue still holding its chain.
    DetachStuck(MacTxDetachStuck),
}

/// The arena of the descriptors `K`.
type ArenaOf<K, const N: usize> = <K as TxDescriptorsKey<N>>::Brand;

/// The port of queue `Q` over its device and the links of `K`.
pub struct TrialPort<'d, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    device: &'d mut TxQueueDevice<Q, K, N>,
    links: &'d mut TxLinks<K, N>,
    mac: &'d mut WifiMacHal<'m, M>,
    arena: &'d Arena<ArenaOf<K, N>, BYTES>,
    program: MacTxProgram,
    indication: &'d LatchRaise<Indication>,
    observed: Observed,
}

impl<'d, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
    TrialPort<'d, 'm, Q, K, M, SIZE, N, BYTES>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    /// The port over `device` and `links`, lent the MAC and the arena, its
    /// chains sent with `program`, its anomaly indicated on `indication`.
    pub const fn new(
        device: &'d mut TxQueueDevice<Q, K, N>,
        links: &'d mut TxLinks<K, N>,
        mac: &'d mut WifiMacHal<'m, M>,
        arena: &'d Arena<ArenaOf<K, N>, BYTES>,
        program: MacTxProgram,
        indication: &'d LatchRaise<Indication>,
    ) -> Self {
        Self {
            device,
            links,
            mac,
            arena,
            program,
            indication,
            observed: Observed::Nothing,
        }
    }

    /// What the hardware last showed.
    pub const fn observed(&self) -> Observed {
        self.observed
    }
}

/// What the port lends the transitions.
pub struct Tools<
    'p,
    'm,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
    const SIZE: usize,
    const N: usize,
    const BYTES: usize,
> {
    mac: &'p mut WifiMacHal<'m, M>,
    links: &'p mut TxLinks<K, N>,
    arena: &'p Arena<ArenaOf<K, N>, BYTES>,
    program: MacTxProgram,
    observed: &'p mut Observed,
    indication: &'p LatchRaise<Indication>,
}

/// The free air's view.
pub struct PortFree<'p, Q: TxQueue, K, const N: usize>(TxFree<'p, Q, K, N>);
/// The view of a chain on the air.
pub struct PortOnAir<'p, Q: TxQueue, K, const N: usize>(TxOnAir<'p, Q, K, N>);
/// The view of the ended chain.
pub struct PortEnded<'p, Q: TxQueue, K, const N: usize>(TxEnded<'p, Q, K, N>);
/// The view of no next chain.
pub struct PortEmpty<'p, Q: TxQueue, K, const N: usize>(TxNextEmpty<'p, Q, K, N>);
/// The view of the prepared next chain.
pub struct PortReady<'p, Q: TxQueue, K, const N: usize>(TxNextReady<'p, Q, K, N>);

/// The next chain's view in the contract's shape.
fn next_of<Q: TxQueue, K, const N: usize>(
    next: TxNextNow<'_, Q, K, N>,
) -> NextNow<PortEmpty<'_, Q, K, N>, PortReady<'_, Q, K, N>> {
    match next {
        TxNextNow::Empty(empty) => NextNow::Empty(PortEmpty(empty)),
        TxNextNow::Ready(ready) => NextNow::Ready(PortReady(ready)),
    }
}

/// The next chain's view in the device's shape.
fn next_from<'p, Q: TxQueue, K, const N: usize>(
    next: NextNow<PortEmpty<'p, Q, K, N>, PortReady<'p, Q, K, N>>,
) -> TxNextNow<'p, Q, K, N> {
    match next {
        NextNow::Empty(PortEmpty(empty)) => TxNextNow::Empty(empty),
        NextNow::Ready(PortReady(ready)) => TxNextNow::Ready(ready),
    }
}

impl<'d, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize> OneQueuePort
    for TrialPort<'d, 'm, Q, K, M, SIZE, N, BYTES>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    type Body = Handle<ArenaOf<K, N>>;
    type Laid = TxLaid<ArenaOf<K, N>, SIZE>;
    type Refused = TxHoldRefused;
    type Tools<'p>
        = Tools<'p, 'm, K, M, SIZE, N, BYTES>
    where
        Self: 'p;
    type Free<'p>
        = PortFree<'p, Q, K, N>
    where
        Self: 'p;
    type OnAir<'p>
        = PortOnAir<'p, Q, K, N>
    where
        Self: 'p;
    type Ended<'p>
        = PortEnded<'p, Q, K, N>
    where
        Self: 'p;
    type Empty<'p>
        = PortEmpty<'p, Q, K, N>
    where
        Self: 'p;
    type Ready<'p>
        = PortReady<'p, Q, K, N>
    where
        Self: 'p;

    fn lay(
        &mut self,
        body: Self::Body,
        frame: FrameAt,
    ) -> Result<Self::Laid, (TxHoldRefused, Self::Body)> {
        lay_out(
            self.arena,
            body,
            TxMpdu {
                at: frame.at,
                length: frame.length,
                hardware_mic_length: 0,
            },
            TxEntry::default(),
            TxCapacity::Minimal,
        )
    }

    fn queue(&mut self) -> QueueOf<'_, Self> {
        let (air, next) = self.device.now();
        QueueNow {
            tools: Tools {
                mac: &mut *self.mac,
                links: &mut *self.links,
                arena: self.arena,
                program: self.program,
                observed: &mut self.observed,
                indication: self.indication,
            },
            air: match air {
                TxAirNow::Free(free) => AirNow::Free(PortFree(free)),
                TxAirNow::OnAir(on_air) => AirNow::OnAir(PortOnAir(on_air)),
                TxAirNow::Ended(ended, _) => AirNow::Ended(PortEnded(ended)),
            },
            next: next_of(next),
        }
    }
}

impl<'p, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
    EmptyNext<Tools<'p, 'm, K, M, SIZE, N, BYTES>> for PortEmpty<'p, Q, K, N>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    type Laid = TxLaid<ArenaOf<K, N>, SIZE>;
    type Ready = PortReady<'p, Q, K, N>;

    fn prepare(
        self,
        tools: &mut Tools<'p, 'm, K, M, SIZE, N, BYTES>,
        first: Self::Laid,
        rest: impl Iterator<Item = Self::Laid>,
    ) -> Self::Ready {
        PortReady(self.0.prepare(tools.links, tools.arena, first, rest))
    }
}

impl<'p, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
    FreeAir<Tools<'p, 'm, K, M, SIZE, N, BYTES>> for PortFree<'p, Q, K, N>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    type Ready = PortReady<'p, Q, K, N>;
    type OnAir = PortOnAir<'p, Q, K, N>;
    type Empty = PortEmpty<'p, Q, K, N>;

    fn send(
        self,
        PortReady(next): Self::Ready,
        through: Position,
        tools: &mut Tools<'p, 'm, K, M, SIZE, N, BYTES>,
    ) -> (Self::OnAir, NextNow<Self::Empty, Self::Ready>) {
        // A position past the chain's last buffer is the whole chain.
        let prefix = TxPrefix::through(Index::clamped(through.get()));
        let (on_air, rest) = self
            .0
            .send(next, prefix, tools.mac, tools.links, tools.program);
        (PortOnAir(on_air), next_of(rest))
    }
}

impl<'p, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
    OnAirChain<Tools<'p, 'm, K, M, SIZE, N, BYTES>> for PortOnAir<'p, Q, K, N>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    type Ended = PortEnded<'p, Q, K, N>;

    fn ended(self, tools: &mut Tools<'p, 'm, K, M, SIZE, N, BYTES>) -> Result<Self::Ended, Self> {
        match self.0.ended(tools.mac) {
            Ok((ended, _)) => Ok(PortEnded(ended)),
            Err(on_air) => Err(Self(on_air)),
        }
    }
}

impl<'p, 'm, Q, K, M, const SIZE: usize, const N: usize, const BYTES: usize>
    EndedChain<Tools<'p, 'm, K, M, SIZE, N, BYTES>> for PortEnded<'p, Q, K, N>
where
    Q: TxQueue,
    K: TxDescriptorsKey<N>,
    M: MacPlacement,
{
    type Body = Handle<ArenaOf<K, N>>;
    type Free = PortFree<'p, Q, K, N>;
    type Empty = PortEmpty<'p, Q, K, N>;
    type Ready = PortReady<'p, Q, K, N>;

    fn settle(
        self,
        next: NextNow<Self::Empty, Self::Ready>,
        tools: &mut Tools<'p, 'm, K, M, SIZE, N, BYTES>,
        kept: FrameSet,
        mut rewrite: impl FnMut(&mut Self::Body, Position),
        mut each: impl FnMut(Self::Body),
    ) -> Settled<Self::Free, Self, NextNow<Self::Empty, Self::Ready>> {
        const {
            if N > CHAIN {
                panic!("a chain's positions are a frame set's")
            }
        }
        match self.0.settle(
            next_from(next),
            tools.mac,
            tools.links,
            tools.arena,
            TxSettlement::new(
                |position: TxPosition<N>| {
                    if kept.contains(position.widen::<CHAIN>().to_u8()) {
                        TxFrameEnd::Kept
                    } else {
                        TxFrameEnd::Released
                    }
                },
                |handle: &mut Handle<ArenaOf<K, N>>, position: TxPosition<N>| {
                    rewrite(handle, position.widen());
                },
                |handle, _| each(handle),
            ),
        ) {
            Ok((free, next)) => Settled::Free(PortFree(free), next_of(next)),
            Err((fault, ended, next)) => {
                *tools.observed = Observed::DetachStuck(fault);
                tools.indication.raise(Indicated::Anomaly.set());
                Settled::Held(Self(ended), next_of(next))
            }
        }
    }
}
