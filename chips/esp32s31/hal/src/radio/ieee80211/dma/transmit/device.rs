//! TRIAL (tasks/701, the forms of ee04b44c and 5c458f31, not for merge):
//! the transmit device holds every buffer for the installation's life.
//!
//! The buffers and their descriptors are one placed value ([`TxPlace`]),
//! claimed once from its DMA static. Each buffer has its descriptor, at its
//! index; the descriptor's buffer word is written once, at the claim. The
//! installation keeps the buffers by `&'static mut`, so a slice of a buffer
//! is an ordinary borrow of it. The MAC only reads a transmit buffer; which
//! frames it reads, and that no slice of them exists then, is the book's
//! order (`oer-chips-family-radio-ieee80211-transmit-book`): a lay writes a
//! buffer no chain holds, a rewrite and a link write under the free view.
//!
//! What a call writes:
//! - a lay ([`Device::lay`]): the MPDU's bytes (the engine's), the FCS
//!   room after them zeroed, the entry (`MPDU_LEN`, every other bit zero)
//!   and the descriptor's control word (size the buffer, length the
//!   transfer, owned, last);
//! - a rewrite ([`Free::rewrite`]): the MPDU's bytes the engine changes;
//! - a link ([`Free::link_single`], [`Free::link_aggregate`]): each
//!   frame's entry fields of the PPDU ([`TxPublication`]) and its
//!   descriptor's link word, zero for the last;
//! - a start ([`Linked::start`]): the queue's program, then ENABLE|VALID.
//!
//! What only this module holds, not a type: the air carries the chain
//! value exactly while the queue holds the chain the last start put on it.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_chips_family_radio_ieee80211_transmit_book::{
    AirNow, Device, Ended, Free, Linked, OnAir, Settled, Stopped,
};
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;

use super::TxTableRefused;
use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorControl,
    WifiTxDmaDescriptorNext, WifiTxMetadataEntryMut,
};
use crate::radio::ieee80211::dma::descriptor::TxDescriptor;
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxAbortCause, MacTxAbortOutcome, MacTxCompletionObservation, MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{TX_ENTRY_BYTES, TX_FCS_BYTES};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue, TxStopReset};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

/// The largest value of a descriptor's size and length fields.
const DESCRIPTOR_FIELD: usize = (1 << WifiTxDmaDescriptorControl::SIZE_WIDTH) - 1;

const _: () = {
    if WifiTxDmaDescriptorControl::LENGTH_WIDTH != WifiTxDmaDescriptorControl::SIZE_WIDTH {
        panic!("a descriptor's length and size fields are as wide");
    }
};

/// One transmit buffer: the eight-byte TX metadata entry at its floor, the
/// MPDU's room after it.
#[repr(C, align(4))]
#[derive(bytemuck::Zeroable)]
pub struct TxBuffer<const ROOM: usize> {
    entry: [u8; TX_ENTRY_BYTES],
    mpdu: [u8; ROOM],
}

/// The buffers, at their indices.
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxBuffers<const N: usize, const ROOM: usize> {
    at: [TxBuffer<ROOM>; N],
}

impl<const N: usize, const ROOM: usize> oer_portable_memory::DmaLayout for TxBuffers<N, ROOM> {
    type Window = DmaWindow;
}

/// The placed value of a transmit installation: `N` buffers of `ROOM`
/// bytes of MPDU room and their descriptors, one a buffer, at its index.
/// Declared by the image with [`dma_static!`](crate::dma_static!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxPlace<const N: usize, const ROOM: usize> {
    buffers: TxBuffers<N, ROOM>,
    descriptors: [TxDescriptor; N],
}

/// What the installation keeps for its life: the buffers, their
/// descriptors and the descriptors' addresses, constants made at the claim.
pub struct TxInstallation<const N: usize, const ROOM: usize> {
    buffers: &'static mut TxBuffers<N, ROOM>,
    descriptors: &'static [TxDescriptor; N],
    addresses: [DmaRef<WifiTxDmaDescriptor>; N],
}

impl<const N: usize, const ROOM: usize> TxInstallation<N, ROOM> {
    /// The installation over `place`, projected in the space `S`, built in
    /// `into`: every descriptor zero but its buffer word, its buffer's
    /// address.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused::Unplaced`]: the place has no DMA address in `S`;
    /// nothing was written.
    pub fn claim<'p, S: DmaSpace>(
        into: &'p mut MaybeUninit<Self>,
        place: Placed<TxPlace<N, ROOM>>,
    ) -> Result<Occupied<'p, Self>, TxTableRefused> {
        const {
            if !ROOM.is_multiple_of(4) {
                panic!("a buffer is whole words, without padding");
            }
        }
        let projected = PlacementProjection::try_with::<S, _, _>(place, |place, projection| {
            let first = projection.table(place.descriptors.iter().map(TxDescriptor::layout))?;
            let mut addresses = [first.first(); N];
            for (address, descriptor) in addresses.iter_mut().zip(&place.descriptors) {
                *address = projection.link(descriptor.layout())?;
            }
            Ok((addresses, projection.link(&place.buffers)?))
        });
        let (place, (addresses, buffers_at)) = projected.map_err(|_| TxTableRefused::Unplaced)?;
        let TxPlace {
            buffers,
            descriptors,
        } = place;
        for at in Index::<N>::every() {
            let descriptor = at.entry(descriptors);
            descriptor.clear();
            descriptor.layout().buffer().write(
                WifiTxDmaDescriptorBuffer::ZERO
                    .with_address(buffers_at.item::<TxBuffer<ROOM>, N>(at)),
            );
        }
        Ok(Occupied::fill(
            into,
            Self {
                buffers,
                descriptors,
                addresses,
            },
        ))
    }

    /// A frame's descriptor control word as it reads now: a probe's
    /// observation of what the MAC left in it.
    pub fn control_word(&self, buffer: Index<N>) -> WifiTxDmaDescriptorControl {
        buffer.entry(self.descriptors).word0()
    }

    /// Link `from` to `to` on the descriptor's side: its one link word.
    fn link_word(&self, from: Index<N>, to: Option<Index<N>>) {
        let next = to.map(|to| *to.entry(&self.addresses));
        from.entry(self.descriptors)
            .layout()
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// Write `publication`'s fields into the entry of the frame in `buffer`.
    fn publish(&mut self, buffer: Index<N>, publication: TxPublication) {
        let mut entry = WifiTxMetadataEntryMut::new(&mut buffer.slot(&mut self.buffers.at).entry);
        let control = entry.control().with_single_assigned(publication.single);
        let delimiters = entry.delimiters().with_deli_num(publication.delimiters);
        entry.set_control(control);
        entry.set_delimiters(delimiters);
    }
}

/// What a link writes into each frame's entry: the PPDU's fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxPublication {
    /// `SINGLE`: the HE single-MPDU container.
    pub single: bool,
    /// `DELI_NUM`: each subframe's delimiters beyond one, in an aggregate.
    pub delimiters: u8,
}

/// What the hardware observed of a chain's end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxEnd {
    /// The queue's completion, taken and acknowledged.
    Completed(MacTxCompletionObservation),
    /// The vendor's abort found VALID set and disabled the queue.
    Aborted,
}

/// The air of a queue: the chain value `C` the last start put on it.
enum Air<C> {
    Free,
    Sending(C),
    Ended(C, TxEnd),
}

/// Queue `Q`'s air, in its place for the installation's life.
pub struct TxQueueAir<Q: TxQueue, C> {
    air: Air<C>,
    _queue: PhantomData<fn() -> Q>,
}

/// The proof of a stop: queue `Q`'s air taken down after the MAC block's
/// reset, which ended every queue's chain.
pub struct TxStopped<Q: TxQueue> {
    _queue: PhantomData<fn() -> Q>,
}

impl<Q: TxQueue> Stopped for TxStopped<Q> {}

impl<Q: TxQueue, C> TxQueueAir<Q, C> {
    /// The air, built in its place from the queue's idle right of the MAC's
    /// opening, which ends here: free.
    pub fn build(place: &mut MaybeUninit<Self>, queue: TxIdle<Q>) -> Occupied<'_, Self> {
        let TxIdle { .. } = queue;
        Occupied::fill(
            place,
            Self {
                air: Air::Free,
                _queue: PhantomData,
            },
        )
    }

    /// The air's stop after the MAC block's reset: the chain value it
    /// carried, if any, let go (the book's `empty` gives the records back);
    /// the place empty, the queue's idle right and the proof for the book.
    pub fn stop<'p>(
        air: Occupied<'p, Self>,
        reset: &TxStopReset,
    ) -> (&'p mut MaybeUninit<Self>, TxIdle<Q>, TxStopped<Q>) {
        let TxStopReset { .. } = reset;
        let (_air, place) = Occupied::vacate(air);
        (
            place,
            TxIdle::new(),
            TxStopped {
                _queue: PhantomData,
            },
        )
    }
}

/// The device of one hardware queue `Q`, lent for one call of the book:
/// the MAC, the installation, the queue's air, and the PPDU's program and
/// fields for a link and a start.
pub struct TxDevice<'a, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> {
    /// The MAC.
    pub mac: &'a mut WifiMacHal<'m, M>,
    /// The installation.
    pub installation: &'a mut TxInstallation<N, ROOM>,
    /// The queue's air.
    pub air: &'a mut TxQueueAir<Q, C>,
    /// The program a start writes. TRIAL: the probe's, for its burst; the
    /// contract carries none (tasks/701, d0cceb2f).
    pub program: MacTxProgram,
    /// The fields a link writes into each entry.
    pub publication: TxPublication,
}

/// The device's parts a view holds.
struct TxView<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> {
    mac: &'d mut WifiMacHal<'m, M>,
    installation: &'d mut TxInstallation<N, ROOM>,
    air: &'d mut Air<C>,
    program: MacTxProgram,
    publication: TxPublication,
    _queue: PhantomData<fn() -> Q>,
}

/// The free view.
pub struct TxFree<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize>(
    TxView<'d, 'm, M, Q, C, N, ROOM>,
);
/// A chain linked from its head, not yet started.
pub struct TxLinked<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> {
    view: TxView<'d, 'm, M, Q, C, N, ROOM>,
    head: Index<N>,
}
/// The view of a chain on the air.
pub struct TxOnAir<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize>(
    TxView<'d, 'm, M, Q, C, N, ROOM>,
);
/// The view of an ended chain.
pub struct TxEnded<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize>(
    TxView<'d, 'm, M, Q, C, N, ROOM>,
);

/// What the abort of the chain on the air gave.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxAborted {
    /// VALID was set: the queue disabled, the chain ended for its
    /// settlement.
    Ended,
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir,
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge,
    /// No chain was on the air: nothing was written.
    NotOnAir,
}

impl<M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize>
    TxDevice<'_, '_, M, Q, C, N, ROOM>
{
    /// The vendor's abort of the queue's chain on the air for `cause`:
    /// when it found VALID set, the chain ended, observed
    /// [`TxEnd::Aborted`].
    pub fn abort<K: oer_portable_settle::SettleCounter + ?Sized>(
        &mut self,
        cause: MacTxAbortCause,
        counter: &K,
    ) -> TxAborted {
        let Air::Sending(_) = self.air.air else {
            return TxAborted::NotOnAir;
        };
        match self
            .mac
            .registers()
            .abort_mac_tx(Q::INDEX, cause, counter, |_aborted| ())
        {
            MacTxAbortOutcome::Aborted(()) => {
                // The `Option`-like take of the air's value: the variant
                // moves from sending to ended with the chain it carries.
                if let Air::Sending(chain) = core::mem::replace(&mut self.air.air, Air::Free) {
                    self.air.air = Air::Ended(chain, TxEnd::Aborted);
                }
                TxAborted::Ended
            }
            MacTxAbortOutcome::OnAir => TxAborted::OnAir,
            MacTxAbortOutcome::NoEdge => TxAborted::NoEdge,
        }
    }

    /// The control word of the frame in `buffer` as it reads now.
    pub fn control_word(&self, buffer: Index<N>) -> WifiTxDmaDescriptorControl {
        self.installation.control_word(buffer)
    }
}

impl<'m, M, Q, C, const N: usize, const BYTES: usize, const ROOM: usize> Device<N, BYTES, 1, C>
    for TxDevice<'_, 'm, M, Q, C, N, ROOM>
where
    M: MacPlacement,
    Q: TxQueue,
{
    type Observation = TxEnd;
    type Free<'d>
        = TxFree<'d, 'm, M, Q, C, N, ROOM>
    where
        Self: 'd;
    type OnAir<'d>
        = TxOnAir<'d, 'm, M, Q, C, N, ROOM>
    where
        Self: 'd;
    type Ended<'d>
        = TxEnded<'d, 'm, M, Q, C, N, ROOM>
    where
        Self: 'd;

    fn air(
        &mut self,
        // One hardware queue: its one index names it.
        _: Index<1>,
    ) -> AirNow<Self::Free<'_>, Self::OnAir<'_>, Self::Ended<'_>> {
        let view = self.view();
        match view.air {
            Air::Free => AirNow::Free(TxFree(view)),
            Air::Sending(_) => AirNow::OnAir(TxOnAir(view)),
            Air::Ended(..) => AirNow::Ended(TxEnded(view)),
        }
    }

    fn lay(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8]) -> Length<BYTES>) {
        let installation = &mut *self.installation;
        let TxBuffer { entry, mpdu } = buffer.slot(&mut installation.buffers.at);
        let length = write(mpdu);
        // The FCS room after the MPDU; no MIC for an open frame (TRIAL: one
        // entry for the installation's open frames, tasks/701 d0cceb2f).
        for byte in mpdu.iter_mut().skip(length.get()).take(TX_FCS_BYTES) {
            *byte = 0;
        }
        // The MPDU with its FCS lies within the room, checked when the
        // constants are chosen; the transfer adds the entry and the size is
        // the whole buffer, both within the descriptor's fields.
        let psdu = length.after::<TX_FCS_BYTES, ROOM>();
        let transfer = psdu.after::<TX_ENTRY_BYTES, DESCRIPTOR_FIELD>();
        let size = Length::<ROOM>::constant::<ROOM>().after::<TX_ENTRY_BYTES, DESCRIPTOR_FIELD>();
        entry.fill(0);
        let mut written = WifiTxMetadataEntryMut::new(entry);
        let control = written.control().with_mpdu_len(psdu.into());
        written.set_control(control);
        buffer
            .entry(installation.descriptors)
            .layout()
            .control()
            .write(
                WifiTxDmaDescriptorControl::ZERO
                    .with_size(size.into())
                    .with_length(transfer.into())
                    .with_tx_last()
                    .with_tx_owned(),
            );
    }
}

impl<'m, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize>
    TxDevice<'_, 'm, M, Q, C, N, ROOM>
{
    fn view(&mut self) -> TxView<'_, 'm, M, Q, C, N, ROOM> {
        TxView {
            mac: &mut *self.mac,
            installation: &mut *self.installation,
            air: &mut self.air.air,
            program: self.program,
            publication: self.publication,
            _queue: PhantomData,
        }
    }
}

impl<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> Free<N, C>
    for TxFree<'d, 'm, M, Q, C, N, ROOM>
{
    type Linked = TxLinked<'d, 'm, M, Q, C, N, ROOM>;
    type OnAir = TxOnAir<'d, 'm, M, Q, C, N, ROOM>;

    fn rewrite(&mut self, buffer: Index<N>, write: impl FnOnce(&mut [u8])) {
        write(&mut buffer.slot(&mut self.0.installation.buffers.at).mpdu);
        // TRIAL: the descriptor owned again until the singles' run compares
        // the word the MAC leaves with the word the lay wrote (tasks/701,
        // ee04b44c).
        let descriptor = buffer.entry(self.0.installation.descriptors);
        descriptor
            .layout()
            .control()
            .write(descriptor.word0().with_tx_owned());
    }

    fn link_single(self, first: Index<N>) -> Self::Linked {
        let Self(view) = self;
        view.installation.publish(first, view.publication);
        view.installation.link_word(first, None);
        TxLinked { view, head: first }
    }

    fn link_aggregate(self, first: Index<N>, rest: impl Iterator<Item = Index<N>>) -> Self::Linked {
        let Self(view) = self;
        let publication = view.publication;
        view.installation.publish(first, publication);
        let mut before = first;
        for at in rest {
            view.installation.publish(at, publication);
            view.installation.link_word(before, Some(at));
            before = at;
        }
        view.installation.link_word(before, None);
        TxLinked { view, head: first }
    }
}

impl<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> Linked<C>
    for TxLinked<'d, 'm, M, Q, C, N, ROOM>
{
    type OnAir = TxOnAir<'d, 'm, M, Q, C, N, ROOM>;

    fn start(self, chain: C) -> Self::OnAir {
        let Self { view, head } = self;
        view.mac.registers().start_chain_mac_tx(
            Q::INDEX,
            *head.entry(&view.installation.addresses),
            view.program,
        );
        *view.air = Air::Sending(chain);
        TxOnAir(view)
    }
}

impl<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> OnAir
    for TxOnAir<'d, 'm, M, Q, C, N, ROOM>
{
    type Ended = TxEnded<'d, 'm, M, Q, C, N, ROOM>;

    fn ended(self) -> Result<Self::Ended, Self> {
        let Self(view) = self;
        let Some(observation) = view.mac.registers().take_mac_tx_completion(Q::INDEX) else {
            return Err(Self(view));
        };
        if let Air::Sending(chain) = core::mem::replace(view.air, Air::Free) {
            *view.air = Air::Ended(chain, TxEnd::Completed(observation));
        }
        Ok(TxEnded(view))
    }
}

impl<'d, 'm, M: MacPlacement, Q: TxQueue, C, const N: usize, const ROOM: usize> Ended<C>
    for TxEnded<'d, 'm, M, Q, C, N, ROOM>
{
    type Free = TxFree<'d, 'm, M, Q, C, N, ROOM>;
    type Observation = TxEnd;

    fn settle(self) -> Result<Settled<Self::Free, C, TxEnd>, Self> {
        let Self(view) = self;
        let Air::Ended(_, end) = view.air else {
            return Err(Self(view));
        };
        // A completed chain is detached; an aborted one the abort disabled.
        if let TxEnd::Completed(_) = end
            && view
                .mac
                .registers()
                .detach_completed_mac_tx(Q::INDEX)
                .is_err()
        {
            return Err(Self(view));
        }
        match core::mem::replace(view.air, Air::Free) {
            Air::Ended(chain, observation) => Ok(Settled {
                free: TxFree(view),
                chain,
                observation,
            }),
            other => {
                *view.air = other;
                Err(Self(view))
            }
        }
    }
}
