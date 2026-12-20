//! TRIAL (tasks/701, not for merge): the port of one transmit queue over
//! the HAL's queue device. The port holds the device, lent; its views lend
//! the device's view with the MAC, the arena and the program its
//! transitions need. The port keeps no state of the queue: its one field
//! of its own is the diagnostic record of what the hardware showed.

use oer_chips_esp32s31_hal::layouts::DmaWindow;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxChainKey;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxHoldRefused;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::TxMpdu;
use oer_chips_esp32s31_hal::radio::ieee80211::dma::transmit::device::{
    TxEndedNow, TxFree, TxLaid, TxOnAir, TxQueueDevice, TxQueueNow, TxSettled, TxStuck, lay_out,
};
use oer_chips_esp32s31_hal::radio::ieee80211::mac::WifiMacHal;
use oer_chips_esp32s31_hal::radio::ieee80211::registers::{
    MacPlacement, MacTxDetachStuck, MacTxProgram,
};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use oer_chips_esp32s31_hal::radio::ieee80211::tx_queue::TxQueue;
use oer_portable_memory::arena::{Arena, Brand, Handle};
use oer_protocols_ieee80211_contracts_port::trial::{
    EndedQueue, FrameAt, FreeQueue, OnAirQueue, OneQueuePort, QueueNow, Settled,
};
use oer_protocols_ieee80211_core_datapath::trial::{InFlight, Turned, offer, turn};

/// What the hardware last showed that it must not do: the port's
/// diagnostic record, written by assignment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    /// Nothing.
    Nothing,
    /// A detach found the queue still holding its chain.
    DetachStuck(MacTxDetachStuck),
}

/// What a view of the port lends its transitions.
pub struct Lent<'p, 'm, B: Brand, M: MacPlacement, const BYTES: usize> {
    mac: &'p mut WifiMacHal<'m, M>,
    arena: &'p Arena<B, BYTES>,
    program: MacTxProgram,
    observed: &'p mut Observed,
}

/// The port of queue `Q` over its device.
pub struct TrialPort<'d, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize>
where
    Q: TxQueue,
    B: Brand,
    M: MacPlacement,
{
    device: &'d mut TxQueueDevice<Q, K, B, T, SIZE>,
    mac: &'d mut WifiMacHal<'m, M>,
    arena: &'d Arena<B, BYTES>,
    program: MacTxProgram,
    observed: Observed,
}

impl<'d, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize>
    TrialPort<'d, 'm, Q, K, B, M, T, SIZE, BYTES>
where
    Q: TxQueue,
    B: Brand,
    M: MacPlacement,
{
    /// The port over `device`, lent the MAC and the arena, its frames sent
    /// with `program`.
    pub const fn new(
        device: &'d mut TxQueueDevice<Q, K, B, T, SIZE>,
        mac: &'d mut WifiMacHal<'m, M>,
        arena: &'d Arena<B, BYTES>,
        program: MacTxProgram,
    ) -> Self {
        Self {
            device,
            mac,
            arena,
            program,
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
    const BYTES: usize,
> {
    hal: TxFree<'p, Q, K, B, T, SIZE>,
    lent: Lent<'p, 'm, B, M, BYTES>,
}

/// The view of the queue with a frame on the air.
pub struct PortOnAir<
    'p,
    'm,
    Q: TxQueue,
    K,
    B: Brand,
    M: MacPlacement,
    T,
    const SIZE: usize,
    const BYTES: usize,
> {
    hal: TxOnAir<'p, Q, K, B, T, SIZE>,
    lent: Lent<'p, 'm, B, M, BYTES>,
}

/// The view of the queue whose frame ended.
pub struct PortEnded<
    'p,
    'm,
    Q: TxQueue,
    K,
    B: Brand,
    M: MacPlacement,
    T,
    const SIZE: usize,
    const BYTES: usize,
> {
    hal: TxEndedNow<'p, Q, K, B, T, SIZE>,
    lent: Lent<'p, 'm, B, M, BYTES>,
}

impl<'d, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize> OneQueuePort<T>
    for TrialPort<'d, 'm, Q, K, B, M, T, SIZE, BYTES>
where
    Q: TxQueue,
    K: TxChainKey<1>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Body = Handle<B>;
    type Laid = TxLaid<B, SIZE>;
    type Refused = TxHoldRefused;
    type Free<'p>
        = PortFree<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
    where
        Self: 'p;
    type OnAir<'p>
        = PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
    where
        Self: 'p;
    type Ended<'p>
        = PortEnded<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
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
        let lent = Lent {
            mac: &mut *self.mac,
            arena: self.arena,
            program: self.program,
            observed: &mut self.observed,
        };
        match self.device.now() {
            TxQueueNow::Free(hal) => QueueNow::Free(PortFree { hal, lent }),
            TxQueueNow::OnAir(hal) => QueueNow::OnAir(PortOnAir { hal, lent }),
            TxQueueNow::Ended(hal) => QueueNow::Ended(PortEnded { hal, lent }),
        }
    }
}

impl<'p, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize> FreeQueue<T>
    for PortFree<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
where
    Q: TxQueue,
    K: TxChainKey<1>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Laid = TxLaid<B, SIZE>;
    type OnAir = PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, BYTES>;

    fn send(self, laid: TxLaid<B, SIZE>, tag: T) -> Self::OnAir {
        let Self { hal, lent } = self;
        let hal = hal.send(lent.mac, lent.arena, laid, lent.program, tag);
        PortOnAir { hal, lent }
    }
}

impl<'p, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize> OnAirQueue<T>
    for PortOnAir<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Ended = PortEnded<'p, 'm, Q, K, B, M, T, SIZE, BYTES>;

    fn tag(&self) -> T {
        self.hal.tag()
    }

    fn ended(self) -> Result<Self::Ended, Self> {
        let Self { hal, lent } = self;
        match hal.ended(lent.mac) {
            Ok(hal) => Ok(PortEnded { hal, lent }),
            Err(hal) => Err(Self { hal, lent }),
        }
    }
}

impl<'p, 'm, Q, K, B, M, T, const SIZE: usize, const BYTES: usize> EndedQueue<T>
    for PortEnded<'p, 'm, Q, K, B, M, T, SIZE, BYTES>
where
    Q: TxQueue,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
    T: Copy,
{
    type Free = PortFree<'p, 'm, Q, K, B, M, T, SIZE, BYTES>;
    type Body = Handle<B>;

    fn tag(&self) -> T {
        self.hal.tag()
    }

    fn settle(self) -> Settled<Self::Free, Handle<B>, T> {
        let Self { hal, lent } = self;
        match hal.settle(lent.mac, lent.arena) {
            Ok(TxSettled { free, handle, tag }) => Settled::Home {
                free: PortFree { hal: free, lent },
                body: handle,
                tag,
            },
            Err(TxStuck { fault, ended: _ }) => {
                // TRIAL: the indication to the core that owns the port's
                // life is not wired here; the record is.
                *lent.observed = Observed::DetachStuck(fault);
                Settled::Held
            }
        }
    }
}

/// What the engine's one frame came to.
pub enum OneFrame<B: Brand> {
    /// The frame did not fit its buffer: the body back, unsent.
    Refused(TxHoldRefused, Handle<B>),
    /// The queue held a frame: the body back, for the next turn.
    Waits(Handle<B>),
    /// Sent; what the turn after it found.
    Turned(Turned<Handle<B>>),
}

/// The engine's one frame over this port: laid, offered, and turned once.
/// Its type check is the trial's: the engine reaches the HAL's device only
/// through the port's views.
pub fn one_frame<'d, 'm, Q, K, B, M, const SIZE: usize, const BYTES: usize>(
    port: &mut TrialPort<'d, 'm, Q, K, B, M, InFlight, SIZE, BYTES>,
    body: Handle<B>,
    frame: FrameAt,
    flight: InFlight,
) -> OneFrame<B>
where
    Q: TxQueue,
    K: TxChainKey<1>,
    B: Brand<Window = DmaWindow>,
    M: MacPlacement,
{
    let laid = match port.lay(body, frame) {
        Ok(laid) => laid,
        Err((refused, body)) => return OneFrame::Refused(refused, body),
    };
    match offer(port, laid, flight) {
        Ok(_sent) => OneFrame::Turned(turn(port)),
        Err(laid) => OneFrame::Waits(laid.into_handle()),
    }
}
