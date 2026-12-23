//! The HAL's receive ring as its keeper serves it.

use core::marker::PhantomData;

use oer_portable_memory_dma::arena::{Brand, Handle};
use oer_portable_memory_placement::Occupied;
use oer_soc_espressif_esp32s31_hal::layouts::{DmaWindow, WifiRxDmaDescriptorControl};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{
    RxRing, Standing, WalkerEdge, WalkerEnabled,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends;

use crate::{KeeperRing, Service};

/// How a ring's state is told in `W` words: the image's choice, which
/// reads the descriptors' control words it reports.
pub trait RingWords<const N: usize, const W: usize> {
    /// The words of `standing` and `controls`.
    fn words(standing: Standing, controls: [WifiRxDmaDescriptorControl; N]) -> [u32; W];
}

/// The published ring in its place, with the counter its doorbell's
/// settles count on, and how its state is told (`E`).
pub struct HalRing<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    K: 'static,
    E,
> {
    ring: Occupied<'static, RxRing<B, BYTES, N, K>>,
    cycles: CycleCounter,
    words: PhantomData<fn() -> E>,
}

impl<B: Brand<Window = DmaWindow> + 'static, const BYTES: usize, const N: usize, K: 'static, E>
    HalRing<B, BYTES, N, K, E>
{
    /// The ring in its place, with its settle counter.
    pub const fn new(
        ring: Occupied<'static, RxRing<B, BYTES, N, K>>,
        cycles: CycleCounter,
    ) -> Self {
        Self {
            ring,
            cycles,
            words: PhantomData,
        }
    }

    /// The ring's place, given back.
    pub fn into_ring(self) -> Occupied<'static, RxRing<B, BYTES, N, K>> {
        self.ring
    }
}

impl<B, const BYTES: usize, const N: usize, K, E, const W: usize> KeeperRing<W>
    for HalRing<B, BYTES, N, K, E>
where
    B: Brand<Window = DmaWindow> + 'static,
    K: Walker + 'static,
    E: RingWords<N, W>,
{
    type Enabled = WalkerEnabled;
    type Edge = WalkerEdge;
    type Buffer = Handle<B>;
    type Control = WifiRxDmaDescriptorControl;

    fn stop(&mut self, enabled: WalkerEnabled) -> WalkerEdge {
        self.ring.stop_walker(enabled)
    }

    fn report(&mut self) -> [u32; W] {
        E::words(self.ring.standing(), self.ring.descriptor_controls())
    }

    fn serve<
        const L: usize,
        const LONGEST: usize,
        const DOWN: usize,
        const SPARES: usize,
        const PLACES: usize,
    >(
        &mut self,
        ends: &mut Ends<'static, 'static, Handle<B>, L, LONGEST, DOWN, SPARES, PLACES>,
    ) -> Service<WifiRxDmaDescriptorControl> {
        let cycles = self.cycles;
        let mut service = self.ring.service(&cycles);
        let mut walk = service.walk();
        let served = ends.serve(&mut walk);
        Service {
            served,
            end: walk.end(),
        }
    }
}
