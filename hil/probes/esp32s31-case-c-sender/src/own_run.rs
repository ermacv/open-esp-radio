//! What the two pair probes do of a run themselves, where a port of the chip has its own: the
//! session's word at a start, and the stop behind the walker's edge.

use core::mem::MaybeUninit;

use oer_portable_memory_dma::arena::Brand;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::Occupied;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{Masked, link::SessionAsks};
use oer_soc_espressif_esp32s31_hal::{
    layouts::DmaWindow,
    radio::ieee80211::{
        client::{PreparedMac, ResetMac},
        dma::receive::{RxRing, RxRingParts, WalkerEdge},
        registers::WifiRxDmaRegisters,
    },
    system::owner::MacInterruptEnable,
};

use crate::radio::{Cold, Failure, MacRun, PowerMasked, Questions, RadioTimer, StartWaits};

/// The phase of a failure of the probes' own.
pub(crate) mod phase {
    /// The receive ring's parts.
    pub(crate) const RING: u32 = 11;
}

impl<N: QueueNotify> Questions<N> {
    /// [`Questions::prepared`], what an ended run left of the session's word let go.
    pub(crate) async fn start(
        &mut self,
        walker: &mut WifiRxDmaRegisters,
        cold: &mut Cold,
        timer: &RadioTimer<'_>,
        seen: impl FnOnce(&ResetMac),
    ) -> Result<(PreparedMac, StartWaits), Failure> {
        self.stop.begin();
        self.prepared(walker, cold, timer, seen).await
    }

    /// Until the session needs a stop.
    pub(crate) async fn stop_needed(&mut self) {
        // The session pends this task's line at its raise, so its poll comes.
        core::future::poll_fn(|_| match self.stop.take() {
            Some(SessionAsks::Stop) => core::task::Poll::Ready(()),
            None => core::task::Poll::Pending,
        })
        .await;
    }
}

/// What a stop gives back.
pub(crate) struct Stopped<'p, 'e, B: Brand<Window = DmaWindow>, const BYTES: usize, const N: usize>
{
    /// The MAC at its reset: the transmit half's retirement borrows it, then
    /// the next cold preparation takes it, or it goes back at rest.
    pub(crate) mac: ResetMac,
    /// The ring's parts, every handle back.
    pub(crate) parts: RxRingParts<B, BYTES, N, WifiRxDmaRegisters>,
    /// The ring's place, empty.
    pub(crate) place: &'p mut MaybeUninit<RxRing<B, BYTES, N, WifiRxDmaRegisters>>,
    /// The power bank, masked.
    pub(crate) power: PowerMasked<'e>,
}

/// The stop after the MAC bank's mask and the walker's edge: the run's halt, the
/// reset of its block, asked of the session, over which the ring is released.
/// The MAC stays the port's, reset, until it is sent home.
pub(crate) async fn stop_after_edge<
    'p,
    'e,
    B,
    N: QueueNotify,
    const BYTES: usize,
    const R: usize,
    Q,
    S,
>(
    questions: &mut Questions<N, S>,
    run: MacRun<'e, Q>,
    bank: &Masked<'_, MacInterruptEnable>,
    ring: Occupied<'p, RxRing<B, BYTES, R, WifiRxDmaRegisters>>,
    edge: WalkerEdge,
    cycles: oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter,
) -> Stopped<'p, 'e, B, BYTES, R>
where
    B: Brand<Window = DmaWindow>,
{
    let (halted, power) = run.halt(bank, edge, &cycles);
    let mac = questions.reset.call(halted).await;
    let (parts, place) = RxRing::release(ring, &mac);
    Stopped {
        mac,
        parts,
        place,
        power,
    }
}

/// The radio level's end while it owes one command's result: answering gives
/// the end back.
pub(crate) type Done<'e, Q, A, N> = oer_portable_memory_hand_over::exchange::Reply<
    'e,
    'static,
    Q,
    A,
    N,
    oer_portable_memory_hand_over::AtomicWaker,
>;
