//! The HAL's receive ring as its keeper serves it.

use oer_portable_memory_dma::arena::{Brand, Handle};
use oer_portable_memory_placement::Occupied;
use oer_soc_espressif_esp32s31_hal::layouts::{DmaWindow, WifiRxDmaDescriptorControl};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::receive::{
    RxRing, WalkerEdge, WalkerEnabled,
};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::Walker;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends;

use crate::{KeeperRing, Service};

/// The published ring in its place, with the counter its doorbell's settles
/// count on.
pub struct HalRing<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    K: 'static,
> {
    ring: Occupied<'static, RxRing<B, BYTES, N, K>>,
    cycles: CycleCounter,
}

impl<B: Brand<Window = DmaWindow> + 'static, const BYTES: usize, const N: usize, K: 'static>
    HalRing<B, BYTES, N, K>
{
    /// The ring in its place, with its settle counter.
    pub const fn new(
        ring: Occupied<'static, RxRing<B, BYTES, N, K>>,
        cycles: CycleCounter,
    ) -> Self {
        Self { ring, cycles }
    }

    /// The ring as it lies, for its composition's own reading of its state
    /// between two services.
    pub fn ring(&mut self) -> &mut RxRing<B, BYTES, N, K> {
        &mut self.ring
    }

    /// The ring's place, given back.
    pub fn into_ring(self) -> Occupied<'static, RxRing<B, BYTES, N, K>> {
        self.ring
    }
}

impl<B, const BYTES: usize, const N: usize, K> KeeperRing for HalRing<B, BYTES, N, K>
where
    B: Brand<Window = DmaWindow> + 'static,
    K: Walker + 'static,
{
    type Enabled = WalkerEnabled;
    type Edge = WalkerEdge;
    type Buffer = Handle<B>;
    type Control = WifiRxDmaDescriptorControl;

    fn stop(&mut self, enabled: WalkerEnabled) -> WalkerEdge {
        self.ring.stop_walker(enabled)
    }

    // Of its own beside the entry, which is as hot: its place in SRAM does not hang
    // on whether it is inlined there.
    #[oer_portable_memory_hot::hot(1)]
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
