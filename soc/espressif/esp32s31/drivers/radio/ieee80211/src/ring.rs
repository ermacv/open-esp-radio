//! The HAL's receive ring as its keeper serves it.

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::receive::{
    RxRing, RxRingParts, Walker, WalkerEdge, WalkerEnabled,
};
use oer_portable_memory_dma::arena::{Brand, HandleSet};
use oer_portable_memory_placement::{Occupied, Uncached};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::layouts::{DmaWindow, WifiRxDmaDescriptorControl};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::client::{OpenMac, ResetMac};
use oer_soc_espressif_esp32s31_hal::radio::ieee80211::registers::{
    MacPlacement, WifiRxDmaRegisters,
};
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::Ends;

use crate::{KeeperRing, Service};

/// The walker of the MAC `M` started on its published ring.
pub type Enabled<M> = WalkerEnabled<<M as MacPlacement>::Mac>;

/// A ring that its port publishes at each start and releases at each stop, and that rests in the
/// port in between ([`Self::Rest`]): its table, its walker's registers and every buffer's handle.
pub trait PublishedRing:
    KeeperRing<Enabled = Enabled<Self::Mac>, Edge = WalkerEdge<<Self::Mac as MacPlacement>::Mac>>
    + Sized
{
    /// Where the registers of the walker's MAC lie.
    type Mac: MacPlacement;
    /// The ring while it is not published.
    type Rest;

    /// The walker's registers, for a start's preparation.
    fn walker(rest: &mut Self::Rest) -> &mut WifiRxDmaRegisters<Self::Mac>;
    /// The ring published over the open MAC, for units of `LONGEST` octets at most, and its walker
    /// enabled.
    fn publish<const LONGEST: usize, Q>(
        rest: Self::Rest,
        mac: &mut OpenMac<Self::Mac, Q>,
    ) -> (Self, Enabled<Self::Mac>);
    /// The ring released over the MAC at its reset, behind the walker's edge.
    fn release(self, mac: &ResetMac<Self::Mac>) -> Self::Rest;
}

/// The published ring in its place, with the counter its doorbell's settles
/// count on.
pub struct HalRing<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    K: 'static,
    C = CycleCounter,
> {
    ring: Occupied<'static, RxRing<B, BYTES, N, K>>,
    cycles: C,
}

impl<B: Brand<Window = DmaWindow> + 'static, const BYTES: usize, const N: usize, K: 'static, C>
    HalRing<B, BYTES, N, K, C>
{
    /// The ring in its place, with its settle counter.
    pub const fn new(ring: Occupied<'static, RxRing<B, BYTES, N, K>>, cycles: C) -> Self {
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

impl<B, const BYTES: usize, const N: usize, K, C> KeeperRing for HalRing<B, BYTES, N, K, C>
where
    B: Brand<Window = DmaWindow> + 'static,
    K: Walker<DmaWindow> + 'static,
    C: SettleCounter + Copy,
{
    type Enabled = WalkerEnabled<K::Placement>;
    type Edge = WalkerEdge<K::Placement>;
    type Spares = HandleSet<B>;
    type Control = WifiRxDmaDescriptorControl;
    const DESCRIPTORS: usize = N;

    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge {
        self.ring.stop_walker(enabled)
    }

    // Of its own beside the entry, which is as hot: its place in SRAM does not hang
    // on whether it is inlined there.
    #[oer_portable_memory_hot::uncached]
    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, HandleSet<B>, L, LONGEST, DOWN, PLACES>,
    ) -> Service<WifiRxDmaDescriptorControl> {
        let cycles = self.cycles;
        let at = oer_portable_machine_riscv::steps::begin();
        let mut service = self.ring.service(&cycles);
        let mut walk = service.walk();
        oer_portable_machine_riscv::steps::end(1, at);
        let served = ends.serve(&mut walk);
        Service {
            served,
            end: {
                let at = oer_portable_machine_riscv::steps::begin();
                let end = walk.end();
                oer_portable_machine_riscv::steps::end(4, at);
                end
            },
        }
    }
}

/// The parts of the HAL's ring over the walker's registers of the MAC `M`.
type Parts<B, const BYTES: usize, const N: usize, M> =
    RxRingParts<B, BYTES, N, WifiRxDmaRegisters<M>>;
/// The HAL's ring over them.
type Ring<B, const BYTES: usize, const N: usize, M> = RxRing<B, BYTES, N, WifiRxDmaRegisters<M>>;

/// The HAL's ring at rest: its parts in their place, and the empty place where it lies published.
#[must_use = "every buffer of the ring lies here"]
pub struct RingRest<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    M: MacPlacement + 'static,
    C = CycleCounter,
> {
    /// Its parts.
    pub parts: Occupied<'static, Parts<B, BYTES, N, M>>,
    /// Its place while it is published, which is not cached ([`Self::new`]).
    place: &'static mut MaybeUninit<Ring<B, BYTES, N, M>>,
    /// What its doorbell's settles count on.
    pub cycles: C,
}

impl<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    M: MacPlacement + 'static,
    C,
> RingRest<B, BYTES, N, M, C>
{
    /// The ring of `parts`, which is published in `place`: its services run without the cache, so
    /// its order lies in memory that is not cached.
    pub const fn new(
        parts: Occupied<'static, Parts<B, BYTES, N, M>>,
        place: Uncached<'static, MaybeUninit<Ring<B, BYTES, N, M>>>,
        cycles: C,
    ) -> Self {
        Self {
            parts,
            place: place.into_mut(),
            cycles,
        }
    }
}

/// The HAL's ring as a port publishes and releases it: beside it the empty place of its parts.
pub struct OwnRing<
    B: Brand<Window = DmaWindow> + 'static,
    const BYTES: usize,
    const N: usize,
    M: MacPlacement + 'static,
    C = CycleCounter,
> {
    ring: HalRing<B, BYTES, N, WifiRxDmaRegisters<M>, C>,
    parts: &'static mut MaybeUninit<Parts<B, BYTES, N, M>>,
}

impl<B, const BYTES: usize, const N: usize, M, C> KeeperRing for OwnRing<B, BYTES, N, M, C>
where
    B: Brand<Window = DmaWindow> + 'static,
    M: MacPlacement + 'static,
    C: SettleCounter + Copy,
{
    type Enabled = Enabled<M>;
    type Edge = WalkerEdge<M::Mac>;
    type Spares = HandleSet<B>;
    type Control = WifiRxDmaDescriptorControl;
    const DESCRIPTORS: usize = N;

    fn stop(&mut self, enabled: Self::Enabled) -> Self::Edge {
        self.ring.stop(enabled)
    }

    // As hot as the service that it passes on.
    #[oer_portable_memory_hot::uncached]
    fn serve<const L: usize, const LONGEST: usize, const DOWN: usize, const PLACES: usize>(
        &mut self,
        ends: &mut Ends<'static, 'static, HandleSet<B>, L, LONGEST, DOWN, PLACES>,
    ) -> Service<WifiRxDmaDescriptorControl> {
        self.ring.serve(ends)
    }
}

impl<B, const BYTES: usize, const N: usize, M, C> PublishedRing for OwnRing<B, BYTES, N, M, C>
where
    B: Brand<Window = DmaWindow> + 'static,
    M: MacPlacement + 'static,
    C: SettleCounter + Copy,
{
    type Mac = M;
    type Rest = RingRest<B, BYTES, N, M, C>;

    fn walker(rest: &mut Self::Rest) -> &mut WifiRxDmaRegisters<M> {
        &mut rest.parts.walker
    }

    fn publish<const LONGEST: usize, Q>(
        rest: Self::Rest,
        mac: &mut OpenMac<M, Q>,
    ) -> (Self, Enabled<M>) {
        let RingRest {
            parts,
            place,
            cycles,
        } = rest;
        let (parts, parts_place) = parts.vacate();
        let (mut ring, start) = mac.publish_ring::<LONGEST, _, _, _, _>(place, parts);
        let enabled = ring.enable_walker(start);
        let ring = Self {
            ring: HalRing::new(ring, cycles),
            parts: parts_place,
        };
        (ring, enabled)
    }

    fn release(self, mac: &ResetMac<M>) -> Self::Rest {
        let Self {
            ring: HalRing { ring, cycles },
            parts,
        } = self;
        let (released, place) = mac.release_ring(ring);
        RingRest {
            parts: Occupied::fill(parts, released),
            place,
            cycles,
        }
    }
}
