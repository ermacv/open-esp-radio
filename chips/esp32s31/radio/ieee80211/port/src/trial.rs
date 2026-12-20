//! TRIAL (tasks/701, not for merge): the port of one transmit queue over
//! the HAL's queue device. The port holds the device, lent; its views lend
//! the device's view with the MAC, the arena and the program its
//! transitions need. The port keeps no state of the queue. A detach the
//! hardware did not let go is its indication to the core that owns the
//! port's life, with the observation in the port's diagnostic record.

use oer_chips_esp32s31_hal::layouts::DmaWindow;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxEndedNow, TxFree, TxLaid, TxOnAir, TxQueueDevice, TxQueueNow, lay_out,
};
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::{TxChainKey, TxHoldRefused, TxMpdu};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacPlacement, MacTxDetachStuck, MacTxProgram,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxQueue;
use oer_portable_hand_over::LatchRaise;
use oer_portable_memory::arena::{Arena, Brand, Handle};
use oer_protocols_ieee80211_contracts_port::trial::{
    EndedQueue, FrameAt, FreeQueue, OnAirQueue, OneQueuePort, QueueNow,
};
use oer_protocols_ieee80211_core_datapath::trial::{InFlight, Turned, Waiting, offer, turn};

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

/// What a view of the port lends its transitions.
pub struct Borrowed<'p, 'm, B: Brand, M: MacPlacement, const BYTES: usize> {
    mac: &'p mut WifiMacHal<'m, M>,
    arena: &'p Arena<B, BYTES>,
    program: MacTxProgram,
    observed: &'p mut Observed,
    indication: &'p LatchRaise<Indication>,
}

/// The port of queue `Q` over its device.
pub struct TrialPort<'d, 'm, Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize>
where
    Q: TxQueue,
    B: Brand,
    M: MacPlacement,
{
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
    mac: &'d mut WifiMacHal<'m, M>,
    arena: &'d Arena<B, BYTES>,
    program: MacTxProgram,
    indication: &'d LatchRaise<Indication>,
    observed: Observed,
}

impl<'d, 'm, Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize>
    TrialPort<'d, 'm, Q, K, B, M, T, SIZE, N, BYTES>
where
    Q: TxQueue,
    B: Brand,
    M: MacPlacement,
{
    /// The port over `device`, lent the MAC and the arena, its chains sent
    /// with `program`, its anomaly indicated on `indication`.
    pub const fn new(
        device: &'d mut TxQueueDevice<Q, K, B, T, SIZE, N>,
        mac: &'d mut WifiMacHal<'m, M>,
        arena: &'d Arena<B, BYTES>,
        program: MacTxProgram,
        indication: &'d LatchRaise<Indication>,
    ) -> Self {
        Self {
            device,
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

/// The free queue's view.
pub struct PortFree<
    'p,
    'm,
    Q: TxQueue,
    K,
    B: Brand,
    M: MacPlacement,
    T,
    const SIZE: usize,
    const N: usize,
    const BYTES: usize,
> {
    hal: TxFree<'p, Q, K, B, T, SIZE, N>,
    lent: Borrowed<'p, 'm, B, M, BYTES>,
}

/// The view of the queue with a chain on the air.
pub struct PortOnAir<
    'p,
    'm,
    Q: TxQueue,
    K,
    B: Brand,
    M: MacPlacement,
    T,
    const SIZE: usize,
    const N: usize,
    const BYTES: usize,
> {
    hal: TxOnAir<'p, Q, K, B, T, SIZE, N>,
    lent: Borrowed<'p, 'm, B, M, BYTES>,
}

/// The view of the queue whose chain ended.
pub struct PortEnded<
    'p,
    'm,
    Q: TxQueue,
    K,
    B: Brand,
    M: MacPlacement,
    T,
    const SIZE: usize,
    const N: usize,
    const BYTES: usize,
> {
    hal: TxEndedNow<'p, Q, K, B, T, SIZE, N>,
    lent: Borrowed<'p, 'm, B, M, BYTES>,
}

impl<'d, 'm, Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize> OneQueuePort<T>
    for TrialPort<'d, 'm, Q, K, B, M, T, SIZE, N, BYTES>
where
    Q: TxQueue,
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Body = Handle<B>;
    type Laid = TxLaid<B, SIZE>;
    type Refused = TxHoldRefused;
    type Free<'p>
        = PortFree<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>
    where
        Self: 'p;
    type OnAir<'p>
        = PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>
    where
        Self: 'p;
    type Ended<'p>
        = PortEnded<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>
    where
        Self: 'p;

    fn lay(
        &mut self,
        body: Handle<B>,
        frame: FrameAt,
    ) -> Result<TxLaid<B, SIZE>, (TxHoldRefused, Handle<B>)> {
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

    fn queue(&mut self) -> QueueNow<Self::Free<'_>, Self::OnAir<'_>, Self::Ended<'_>> {
        let lent = Borrowed {
            mac: &mut *self.mac,
            arena: self.arena,
            program: self.program,
            observed: &mut self.observed,
            indication: self.indication,
        };
        match self.device.now() {
            TxQueueNow::Free(hal) => QueueNow::Free(PortFree { hal, lent }),
            TxQueueNow::OnAir(hal) => QueueNow::OnAir(PortOnAir { hal, lent }),
            TxQueueNow::Ended(hal) => QueueNow::Ended(PortEnded { hal, lent }),
        }
    }
}

impl<'p, 'm, Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize> FreeQueue<T>
    for PortFree<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>
where
    Q: TxQueue,
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Laid = TxLaid<B, SIZE>;
    type OnAir = PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>;

    fn send<I: Iterator<Item = (TxLaid<B, SIZE>, T)>>(
        self,
        first: (TxLaid<B, SIZE>, T),
        rest: I,
    ) -> (Self::OnAir, I) {
        let Self { hal, lent } = self;
        let (hal, rest) = hal.send(lent.mac, lent.arena, first, rest, lent.program);
        (PortOnAir { hal, lent }, rest)
    }
}

impl<'p, 'm, Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize> OnAirQueue
    for PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Ended = PortEnded<'p, 'm, Q, K, B, M, T, SIZE, N, BYTES>;

    fn ended(self) -> Result<Self::Ended, Self> {
        let Self { hal, lent } = self;
        match hal.ended(lent.mac) {
            Ok(hal) => Ok(PortEnded { hal, lent }),
            Err(hal) => Err(Self { hal, lent }),
        }
    }
}

impl<Q, K, B, M, T, const SIZE: usize, const N: usize, const BYTES: usize> EndedQueue<T>
    for PortEnded<'_, '_, Q, K, B, M, T, SIZE, N, BYTES>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Body = Handle<B>;

    fn settle(self, each: impl FnMut(Handle<B>, T)) {
        let Self { hal, lent } = self;
        if let Err(fault) = hal.settle(lent.mac, lent.arena, each) {
            *lent.observed = Observed::DetachStuck(fault);
            lent.indication.raise(Indicated::Anomaly.set());
        }
    }
}

/// What the engine's one chain came to.
pub enum OneChain<B: Brand, const SIZE: usize, I> {
    /// The first frame did not fit its buffer (the network's input): its
    /// body back, unsent.
    Refused(TxHoldRefused, Handle<B>),
    /// The queue held a chain: the frames back, for the next turn.
    Waits(Waiting<TxLaid<B, SIZE>, I>),
    /// Sent: what `rest` still holds, and what the turn after it found.
    Sent(I, Turned),
}

/// The engine's chain over this port: the first frame laid, the chain
/// offered and turned once. Its type check is the trial's: the engine
/// reaches the HAL's device only through the port's views.
pub fn one_chain<'d, 'm, Q, K, B, M, I, const SIZE: usize, const N: usize, const BYTES: usize>(
    port: &mut TrialPort<'d, 'm, Q, K, B, M, InFlight, SIZE, N, BYTES>,
    body: Handle<B>,
    frame: FrameAt,
    flight: InFlight,
    rest: I,
    each: impl FnMut(Handle<B>, InFlight),
) -> OneChain<B, SIZE, I>
where
    Q: TxQueue,
    K: TxChainKey<N>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    I: Iterator<Item = (TxLaid<B, SIZE>, InFlight)>,
{
    let laid = match port.lay(body, frame) {
        Ok(laid) => laid,
        Err((refused, body)) => return OneChain::Refused(refused, body),
    };
    match offer(port, (laid, flight), rest) {
        Ok(rest) => OneChain::Sent(rest, turn(port, each)),
        Err(waiting) => OneChain::Waits(waiting),
    }
}
