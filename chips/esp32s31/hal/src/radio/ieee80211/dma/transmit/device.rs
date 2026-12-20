//! TRIAL (tasks/701, the form of 1ed01683, not for merge): a queue's
//! device holds only the chain on the air.
//!
//! Each buffer of a transmit arena has its own descriptor, at the buffer's
//! index, in a table beside the arena ([`tx_descriptors!`](crate::tx_descriptors!)).
//! The descriptor's own two words (control, buffer address) are written
//! when its frame is laid out ([`TxLanes::lay_out`]), lent the buffer's
//! handle; at a send each frame's descriptor gets one word, its link,
//! since the order of a PPDU is decided there.
//!
//! Beside each descriptor the CPU keeps the buffer's lane: `Off`, or on a
//! chain with the frame's record (`R`, the sender's small `Copy` value that
//! goes down with the buffer and comes back with it), the span its handle
//! had and the link to the next buffer. A queue's device
//! ([`TxQueueDevice`]) holds one fact, its air: free, a chain on the air,
//! or that chain ended with its completion; a chain is named by its first
//! buffer. Frames that wait are not here: their handles and records are
//! the sender's.
//!
//! What only this module holds, not a type: a lane is on a chain exactly
//! while its buffer is lent by a send; from a chain's first buffer the
//! links reach the last within the arena's count, without a cycle; each
//! descriptor's link word names the buffer its lane's link names.

use core::marker::PhantomData;
use core::mem::{MaybeUninit, replace};

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, BufferIndex, Handle, Released, Span};
use oer_portable_settle::SettleCounter;

use super::{TxHoldRefused, TxTableRefused};
use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorNext,
    WifiTxMetadataEntryMut,
};
use crate::radio::ieee80211::dma::descriptor::{TxDescriptor, tx_owned_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxAbortCause, MacTxAbortOutcome, MacTxCompletionObservation, MacTxDetachStuck,
    MacTxProgram,
};
use crate::radio::ieee80211::tx_frame::{TX_ENTRY_BYTES, TxCapacity, TxEntry, TxFrame};
use crate::radio::ieee80211::tx_queue::{TxIdle, TxQueue, TxStopReset};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

/// The descriptors of a transmit arena, one a buffer, at its index.
/// Placed by [`tx_descriptors!`](crate::tx_descriptors!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxBufferDescriptors<const N: usize> {
    at: [TxDescriptor; N],
}

/// The key of the descriptor table of the arena [`Self::Brand`], `N` its
/// count: a type with one table.
///
/// # Safety
///
/// [`TxDescriptorsKey::claim`] gives a placement of a static that no other
/// key names, at most once over the image's run. Only
/// [`tx_descriptors!`](crate::tx_descriptors!) implements this trait.
#[expect(
    unsafe_code,
    reason = "a transmit arena's descriptor key names its one table"
)]
pub unsafe trait TxDescriptorsKey<const N: usize>: Sized + 'static {
    /// The arena whose buffers the descriptors are.
    type Brand: Brand<Window = DmaWindow>;
    /// The key's table, the first time; `None` once claimed.
    #[doc(hidden)]
    fn claim() -> Option<Placed<TxBufferDescriptors<N>>>;
}

/// Declare the descriptor table of the transmit arena `brand`, one a
/// buffer, its length the brand's count, placed in the DMA memory of
/// `block`:
///
/// ```ignore
/// oer_chips_esp32s31_hal::tx_descriptors! {
///     pub(crate) Sent: for Frames, in block "transmit_descriptors";
/// }
/// ```
#[macro_export]
macro_rules! tx_descriptors {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident: for $brand:ty, in block $block:literal;
    ) => {
        $(#[$meta])*
        $vis enum $name {}

        const _: () = {
            $crate::dma_static! {
                static PLACE: $crate::radio::ieee80211::dma::transmit::device::TxBufferDescriptors<
                    { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                > = zeroed in block $block;
            }

            // SAFETY: `PLACE` is a static of this anonymous constant, which
            // nothing outside it names, and its `take` gives its value at
            // most once. The impl is this macro's, audited in the HAL's
            // home.
            unsafe impl
                $crate::radio::ieee80211::dma::transmit::device::TxDescriptorsKey<
                    { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                > for $name
            {
                type Brand = $brand;

                fn claim() -> ::core::option::Option<
                    $crate::system::memory::dma_static::Placed<
                        $crate::radio::ieee80211::dma::transmit::device::TxBufferDescriptors<
                            { <$brand as ::oer_portable_memory::arena::Brand>::COUNT },
                        >,
                    >,
                > {
                    PLACE.take()
                }
            }
        };
    };
}

/// A buffer's link on the CPU's side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link<const N: usize> {
    /// The chain's last buffer.
    End,
    /// The next buffer.
    Next(Index<N>),
}

/// A buffer's lane: on no chain, or on one with what came down with it.
enum Lane<B: Brand, R, const N: usize> {
    Off,
    On {
        record: R,
        span: Span<B>,
        link: Link<N>,
    },
}

/// The descriptors of the arena of `K` and the lanes beside them: one owner
/// for every queue, lent to each step.
pub struct TxLanes<K: TxDescriptorsKey<N>, R, const N: usize> {
    descriptors: &'static TxBufferDescriptors<N>,
    /// Each descriptor's address, as the MAC follows a link: constants,
    /// made once at the claim from the table's projection, not a state.
    addresses: [DmaRef<WifiTxDmaDescriptor>; N],
    lanes: [Lane<K::Brand, R, N>; N],
}

/// Where a frame lies in its buffer: the eight-byte entry at the handle's
/// first byte, the MPDU right after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxLaidMpdu {
    /// The MPDU's bytes, without the MIC and the FCS the MAC appends.
    pub length: usize,
    /// The MIC the MAC appends.
    pub hardware_mic_length: usize,
}

impl<K: TxDescriptorsKey<N>, R: Copy, const N: usize> TxLanes<K, R, N> {
    /// The key's table, projected in the space `S`, built in `place`:
    /// every descriptor zero, every lane off.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused`]: the table was claimed before, or it has no DMA
    /// address in `S` (nothing was written).
    pub fn claim<S: DmaSpace>(
        place: &mut MaybeUninit<Self>,
    ) -> Result<Occupied<'_, Self>, TxTableRefused> {
        const {
            if N != <K::Brand as Brand>::COUNT {
                panic!("an arena's descriptors are one a buffer")
            }
        }
        let table = K::claim().ok_or(TxTableRefused::Claimed)?;
        let projected = PlacementProjection::try_with::<S, _, _>(table, |table, projection| {
            let first = projection.table(table.at.iter().map(TxDescriptor::layout))?;
            let mut addresses = [first.first(); N];
            for (address, descriptor) in addresses.iter_mut().zip(&table.at) {
                *address = projection.link(descriptor.layout())?;
            }
            Ok(addresses)
        });
        let (descriptors, addresses) = projected.map_err(|_| TxTableRefused::Unplaced)?;
        for descriptor in &descriptors.at {
            descriptor.clear();
        }
        Ok(Occupied::fill(
            place,
            Self {
                descriptors,
                addresses,
                lanes: core::array::from_fn(|_| Lane::Off),
            },
        ))
    }

    /// Lay the frame `mpdu` out in `handle`'s buffer, its entry at the
    /// handle's first byte and the MPDU after it: the entry written (its
    /// length, `entry`'s fields, the rest zero), the bytes after the MPDU
    /// up to the capacity zeroed, and the buffer's descriptor given its own
    /// two words, the control word (capacity, transfer, owned, last) and
    /// the buffer's address. The link is the send's. The handle stays the
    /// caller's.
    ///
    /// # Errors
    ///
    /// [`TxHoldRefused`], before any write but the layout's own refusal:
    /// the frame does not fit the buffer, or the capacity is wider than its
    /// field.
    pub fn lay_out<const BYTES: usize>(
        &self,
        arena: &Arena<K::Brand, BYTES>,
        handle: &mut Handle<K::Brand>,
        mpdu: TxLaidMpdu,
        entry: TxEntry,
        capacity: TxCapacity,
    ) -> Result<(), TxHoldRefused> {
        let frame = TxFrame::lay_out(
            arena.bytes_mut(handle),
            mpdu.length,
            mpdu.hardware_mic_length,
            entry,
            capacity,
        )
        .map_err(TxHoldRefused::Frame)?;
        let word = tx_owned_word(frame.descriptor_capacity(), frame.transfer_length())
            .ok_or(TxHoldRefused::Capacity)?;
        let descriptor = handle.index::<N>().entry(&self.descriptors.at).layout();
        descriptor
            .buffer()
            .write(WifiTxDmaDescriptorBuffer::ZERO.with_address(arena.address(handle)));
        descriptor.control().write(word);
        Ok(())
    }

    /// Give the descriptor of a frame the MAC sent back to the hardware for
    /// another send: its control word as laid out, owned again. Lent the
    /// handle, as the layout is.
    pub fn reown(&self, handle: &Handle<K::Brand>) {
        let descriptor = handle.index::<N>().entry(&self.descriptors.at);
        descriptor
            .layout()
            .control()
            .write(descriptor.word0().with_tx_owned());
    }

    /// A lent frame's lane on its chain, linked to `link`, and its
    /// descriptor's one link word.
    fn put_on(&mut self, frame: (Index<N>, R, Span<K::Brand>), link: Link<N>) {
        let (at, record, span) = frame;
        *at.slot(&mut self.lanes) = Lane::On { record, span, link };
        self.link_word(at, link);
    }

    /// Link `from` to `to` on the descriptor's side: its one link word.
    fn link_word(&self, from: Index<N>, to: Link<N>) {
        let next = match to {
            Link::End => None,
            Link::Next(to) => Some(*to.entry(&self.addresses)),
        };
        from.entry(&self.descriptors.at)
            .layout()
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// Every buffer of the chain from `first`, in its order, back by
    /// `observation`'s release to `each` with its record; every lane off.
    /// The walk takes at most the arena's count of steps.
    fn release<const BYTES: usize>(
        &mut self,
        arena: &Arena<K::Brand, BYTES>,
        observation: Ended,
        first: Index<N>,
        mut each: impl FnMut(Handle<K::Brand>, R),
    ) {
        let mut at = Link::Next(first);
        for _ in Index::<N>::every() {
            let Link::Next(buffer) = at else { break };
            // TRIAL: an arm the module's own steps exclude (a chain's link
            // reaches only lanes on it), reported, not a type.
            let Lane::On { record, span, link } = replace(buffer.slot(&mut self.lanes), Lane::Off)
            else {
                break;
            };
            at = link;
            let index = BufferIndex::of(buffer);
            #[expect(unsafe_code, reason = "the transmit chain's one release proof")]
            // SAFETY: `observation` names how the queue the chain was sent on
            // let it go, each after the hardware's last access to it:
            // `Detached`, the completion taken and the detach read ENABLE
            // and VALID clear (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`);
            // `Aborted`, the vendor's abort found VALID set and disabled the
            // queue (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`); `Reset`,
            // the MAC block's reset after a stop ended every queue's chain
            // (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`,
            // `HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220`). Each is
            // made only where that was observed, from the view of the queue
            // whose chain begins at `first`. A lane is on a chain only while
            // its buffer is lent by the send that linked it, and it goes off
            // here, so each lending is released once. The MAC only reads a
            // transmit buffer: its bytes are the CPU's as they were lent,
            // over the span the handle had. Not held by a type: the walk
            // (this module's links) and that the observation is of the
            // opening the chain was sent in (step 13).
            let released = unsafe { Released::assume(index, span) };
            let (Ended::Detached | Ended::Aborted | Ended::Reset) = observation;
            each(arena.reclaim(released), record);
        }
    }
}

/// How a queue let its chain go: the observation a release cites.
#[derive(Clone, Copy)]
enum Ended {
    Detached,
    Aborted,
    Reset,
}

/// The queue's air.
#[derive(Clone, Copy)]
enum Air<const N: usize> {
    Free,
    Sending(Index<N>),
    Ended(Index<N>, MacTxCompletionObservation),
}

/// Queue `Q` over an arena of `N` buffers: its air alone.
pub struct TxQueueDevice<Q: TxQueue, const N: usize> {
    air: Air<N>,
    _queue: PhantomData<fn() -> Q>,
}

/// The device's air now: one view a state.
pub enum TxAirNow<'d, Q: TxQueue, const N: usize> {
    /// No chain on the air.
    Free(TxFree<'d, Q, N>),
    /// A chain on the air.
    OnAir(TxOnAir<'d, Q, N>),
    /// The chain ended, with its completion.
    Ended(TxEnded<'d, Q, N>, MacTxCompletionObservation),
}

/// The free air's view.
pub struct TxFree<'d, Q: TxQueue, const N: usize> {
    air: &'d mut Air<N>,
    _queue: PhantomData<fn() -> Q>,
}

/// The view of a chain on the air: the air and the chain's first buffer.
pub struct TxOnAir<'d, Q: TxQueue, const N: usize> {
    air: &'d mut Air<N>,
    first: Index<N>,
    _queue: PhantomData<fn() -> Q>,
}

/// The view of the ended chain.
pub struct TxEnded<'d, Q: TxQueue, const N: usize> {
    air: &'d mut Air<N>,
    first: Index<N>,
    _queue: PhantomData<fn() -> Q>,
}

/// What the abort of the chain on the air gave.
pub enum TxAborted<'d, Q: TxQueue, const N: usize> {
    /// VALID was set: the queue disabled, every frame back, the air free.
    Released(TxFree<'d, Q, N>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxOnAir<'d, Q, N>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxOnAir<'d, Q, N>),
}

/// What a send writes into each frame's entry: the publication's fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxPublication {
    /// `SINGLE`: the HE single-MPDU container.
    pub single: bool,
    /// `DELI_NUM`: each subframe's delimiters beyond one, in an aggregate.
    pub delimiters: u8,
}

/// A send's frames: the first and the rest, each its handle and record.
pub struct TxFrames<B: Brand, R, I> {
    /// The PPDU's first frame.
    pub first: (Handle<B>, R),
    /// The frames after it, in their order.
    pub rest: I,
}

impl<Q: TxQueue, const N: usize> TxQueueDevice<Q, N> {
    /// The device, built in its place from the queue's idle right of the
    /// MAC's opening, which ends here: the air free.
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

    /// The air now: the view of its one state.
    pub fn now(&mut self) -> TxAirNow<'_, Q, N> {
        let Self { air, .. } = self;
        match *air {
            Air::Free => TxAirNow::Free(TxFree {
                air,
                _queue: PhantomData,
            }),
            Air::Sending(first) => TxAirNow::OnAir(TxOnAir {
                air,
                first,
                _queue: PhantomData,
            }),
            Air::Ended(first, completion) => TxAirNow::Ended(
                TxEnded {
                    air,
                    first,
                    _queue: PhantomData,
                },
                completion,
            ),
        }
    }

    /// The device's stop after the MAC block's reset: the chain on the air
    /// or ended, if any, back to `each` with its records; the place empty
    /// and the queue's idle right, for its part of the reset.
    pub fn stop<'p, K: TxDescriptorsKey<N>, R: Copy, const BYTES: usize>(
        device: Occupied<'p, Self>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        reset: &TxStopReset,
        each: impl FnMut(Handle<K::Brand>, R),
    ) -> (&'p mut MaybeUninit<Self>, TxIdle<Q>) {
        let TxStopReset { .. } = reset;
        let (device, place) = Occupied::vacate(device);
        match device.air {
            Air::Free => {}
            Air::Sending(first) | Air::Ended(first, _) => {
                lanes.release(arena, Ended::Reset, first, each);
            }
        }
        (place, TxIdle::new())
    }
}

impl<'d, Q: TxQueue, const N: usize> TxFree<'d, Q, N> {
    /// Put `frames` on the air as one PPDU with `program`: each frame's
    /// entry given `publication`'s fields, its buffer lent, its lane on the
    /// chain with its record, its descriptor's link written (the next
    /// frame's descriptor, zero for the last), then the queue published at
    /// the first frame's descriptor.
    pub fn send<K, R, M, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        program: MacTxProgram,
        publication: TxPublication,
        frames: TxFrames<K::Brand, R, impl Iterator<Item = (Handle<K::Brand>, R)>>,
    ) -> TxOnAir<'d, Q, N>
    where
        K: TxDescriptorsKey<N>,
        R: Copy,
        M: MacPlacement,
    {
        let TxFrames { first, rest } = frames;
        // Each lane is written once, whole, when its link is known: the
        // frame before is held here until then.
        let (head, record, span) = lend::<K, R, N, BYTES>(arena, first, publication);
        let mut before = (head, record, span);
        for frame in rest {
            let (at, record, span) = lend::<K, R, N, BYTES>(arena, frame, publication);
            lanes.put_on(before, Link::Next(at));
            before = (at, record, span);
        }
        lanes.put_on(before, Link::End);
        mac.registers()
            .start_chain_mac_tx(Q::INDEX, *head.entry(&lanes.addresses), program);
        *self.air = Air::Sending(head);
        TxOnAir {
            air: self.air,
            first: head,
            _queue: PhantomData,
        }
    }
}

/// Write `publication`'s fields into the entry of `frame`'s buffer and lend
/// it: its index, record and span.
fn lend<K: TxDescriptorsKey<N>, R, const N: usize, const BYTES: usize>(
    arena: &Arena<K::Brand, BYTES>,
    frame: (Handle<K::Brand>, R),
    publication: TxPublication,
) -> (Index<N>, R, Span<K::Brand>) {
    let (mut handle, record) = frame;
    publish_entry(arena.bytes_mut(&mut handle), publication);
    let span = handle.span();
    let (index, _address) = arena.lend(handle);
    (index.index::<N>(), record, span)
}

/// Write `publication`'s fields into a laid-out buffer's entry, the rest as
/// laid. TRIAL: the entry is read and written through a zip over the
/// handle's bytes, so a handle shorter than the entry (none: a transmit
/// handle is its whole buffer, by this module's own making) would get its
/// bytes only; the type does not say it.
fn publish_entry(bytes: &mut [u8], publication: TxPublication) {
    let mut entry = [0_u8; TX_ENTRY_BYTES];
    for (copy, byte) in entry.iter_mut().zip(bytes.iter()) {
        *copy = *byte;
    }
    let mut written = WifiTxMetadataEntryMut::new(&mut entry);
    let control = written.control().with_single_assigned(publication.single);
    let delimiters = written.delimiters().with_deli_num(publication.delimiters);
    written.set_control(control);
    written.set_delimiters(delimiters);
    for (byte, copy) in bytes.iter_mut().zip(entry) {
        *byte = copy;
    }
}

impl<'d, Q: TxQueue, const N: usize> TxOnAir<'d, Q, N> {
    /// The chain's end, if the MAC reports it: the queue's completion
    /// taken and acknowledged.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> Result<(TxEnded<'d, Q, N>, MacTxCompletionObservation), Self> {
        let Some(observation) = mac.registers().take_mac_tx_completion(Q::INDEX) else {
            return Err(self);
        };
        *self.air = Air::Ended(self.first, observation);
        Ok((
            TxEnded {
                air: self.air,
                first: self.first,
                _queue: PhantomData,
            },
            observation,
        ))
    }

    /// The vendor's abort of the queue for `cause`: when it found VALID set,
    /// every frame back to `each` with its record, the air free.
    pub fn abort<K, R, M, C, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        cause: MacTxAbortCause,
        counter: &C,
        each: impl FnMut(Handle<K::Brand>, R),
    ) -> TxAborted<'d, Q, N>
    where
        K: TxDescriptorsKey<N>,
        R: Copy,
        M: MacPlacement,
        C: SettleCounter + ?Sized,
    {
        match mac
            .registers()
            .abort_mac_tx(Q::INDEX, cause, counter, |_aborted| ())
        {
            MacTxAbortOutcome::Aborted(()) => {
                lanes.release(arena, Ended::Aborted, self.first, each);
                *self.air = Air::Free;
                TxAborted::Released(TxFree {
                    air: self.air,
                    _queue: PhantomData,
                })
            }
            MacTxAbortOutcome::OnAir => TxAborted::OnAir(self),
            MacTxAbortOutcome::NoEdge => TxAborted::NoEdge(self),
        }
    }
}

impl<'d, Q: TxQueue, const N: usize> TxEnded<'d, Q, N> {
    /// Detach the queue, then give every frame of the chain back to `each`
    /// in its order, its handle and its record; the air free.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`] with the view: ENABLE or VALID still set after
    /// the detach, which the hardware must not do; nothing given back, every
    /// record kept on its lane, the air still ended (a later settlement
    /// detaches again), for the caller's indication; the stop's reset gives
    /// the chain back.
    pub fn settle<K, R, M, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        each: impl FnMut(Handle<K::Brand>, R),
    ) -> Result<TxFree<'d, Q, N>, (MacTxDetachStuck, Self)>
    where
        K: TxDescriptorsKey<N>,
        R: Copy,
        M: MacPlacement,
    {
        if let Err(stuck) = mac.registers().detach_completed_mac_tx(Q::INDEX) {
            return Err((stuck, self));
        }
        lanes.release(arena, Ended::Detached, self.first, each);
        *self.air = Air::Free;
        Ok(TxFree {
            air: self.air,
            _queue: PhantomData,
        })
    }
}
