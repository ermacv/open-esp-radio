//! TRIAL (tasks/701, the form of 94fd658e, not for merge): a queue's
//! device holds only the chain on the air.
//!
//! Each buffer of a transmit arena has its own descriptor, at the buffer's
//! index, in a table beside the arena ([`tx_descriptors!`](crate::tx_descriptors!)).
//! The descriptor's buffer word is the buffer's floor address for its whole
//! life: written once, when the table is claimed. Its control word is
//! written when its frame is laid out ([`TxLanes::lay`]), which takes the
//! buffer's handle and gives the laid frame ([`TxLaid`]); at a send each
//! frame's descriptor gets one word, its link, from the order the frames
//! come in. The CPU keeps no link.
//!
//! Beside each descriptor the CPU keeps the buffer's lane: `Off`, or on a
//! queue's chain with the frame's record (`R`, the sender's small `Copy`
//! value that goes down with the buffer and comes back with it) and the
//! span its handle had. A release walks every lane and takes those of its
//! queue. A queue's device ([`TxQueueDevice`]) holds one fact, its air:
//! free, a chain on the air, or that chain ended with its completion; a
//! chain is named by its first frame's record. Frames that wait are not
//! here: their laid frames and records are the sender's.
//!
//! What only this module holds, not a type: a lane is on a queue's chain
//! exactly while its buffer is lent by a send on that queue; each
//! descriptor's link word names the next frame of the send that lent it.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, Brand, BufferIndex, Handle, Released, Span};
use oer_portable_settle::SettleCounter;

use super::{TxHoldRefused, TxTableRefused};
use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorControl,
    WifiTxDmaDescriptorNext, WifiTxMetadataEntryMut,
};
use crate::radio::ieee80211::dma::descriptor::{TxDescriptor, tx_owned_word};
use crate::radio::ieee80211::dma::space::DmaSpace;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::{
    MacPlacement, MacTxAbortCause, MacTxAbortOutcome, MacTxCompletionObservation, MacTxDetachStuck,
    MacTxProgram, MacTxQueueIndex,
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

/// A buffer's lane: on no chain, or on a queue's chain with what came
/// down with it. Data: read whole, written whole.
enum Lane<B: Brand, R> {
    Off,
    On {
        queue: MacTxQueueIndex,
        record: R,
        span: Span<B>,
    },
}

impl<B: Brand, R: Copy> Clone for Lane<B, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, R: Copy> Copy for Lane<B, R> {}

/// The descriptors of the arena of `K` and the lanes beside them: one owner
/// for every queue, lent to each step.
pub struct TxLanes<K: TxDescriptorsKey<N>, R, const N: usize> {
    descriptors: &'static TxBufferDescriptors<N>,
    /// Each descriptor's address, as the MAC follows a link: constants,
    /// made once at the claim from the table's projection, not a state.
    addresses: [DmaRef<WifiTxDmaDescriptor>; N],
    lanes: [Lane<K::Brand, R>; N],
}

/// A frame laid out in its buffer: the buffer's handle, which only a
/// layout makes and only a send takes.
pub struct TxLaid<B: Brand> {
    handle: Handle<B>,
}

impl<B: Brand> TxLaid<B> {
    /// The buffer's handle back: the frame is no longer laid.
    pub fn into_handle(self) -> Handle<B> {
        self.handle
    }
}

/// A layout's refusal, with the handle it was lent.
pub struct TxLayRefused<B: Brand> {
    /// Why.
    pub refused: TxHoldRefused,
    /// The buffer's handle, back.
    pub handle: Handle<B>,
}

/// What may be written in a laid frame, apart from the lanes: its MPDU's
/// head and its descriptor's control word. A laid frame is in no lane, so
/// nothing here reaches a descriptor the MAC may read.
pub struct TxLaidAccess<K: TxDescriptorsKey<N>, const N: usize> {
    descriptors: &'static TxBufferDescriptors<N>,
    _key: PhantomData<K>,
}

impl<K: TxDescriptorsKey<N>, const N: usize> Clone for TxLaidAccess<K, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: TxDescriptorsKey<N>, const N: usize> Copy for TxLaidAccess<K, N> {}

impl<K: TxDescriptorsKey<N>, const N: usize> TxLaidAccess<K, N> {
    /// The first `KB` bytes of a laid frame's MPDU, as an array (its frame
    /// control field for a Retry mark), its size checked where this is
    /// built.
    pub fn mpdu_head<'l, const KB: usize, const BYTES: usize>(
        &self,
        arena: &Arena<K::Brand, BYTES>,
        laid: &'l mut TxLaid<K::Brand>,
    ) -> &'l mut [u8; KB] {
        arena.at_mut::<TX_ENTRY_BYTES, KB>(&mut laid.handle)
    }

    /// Give the descriptor of a frame the MAC sent back to the hardware for
    /// another send: its control word as it reads, owned again.
    pub fn reown(&self, laid: &TxLaid<K::Brand>) {
        let descriptor = laid.handle.index::<N>().entry(&self.descriptors.at);
        descriptor
            .layout()
            .control()
            .write(descriptor.word0().with_tx_owned());
    }

    /// A laid frame's descriptor control word as it reads now: a probe's
    /// observation of what the MAC left in it.
    pub fn control_word(&self, laid: &TxLaid<K::Brand>) -> WifiTxDmaDescriptorControl {
        laid.handle.index::<N>().entry(&self.descriptors.at).word0()
    }
}

/// Where a frame lies in its buffer: the eight-byte entry at the buffer's
/// floor, the MPDU right after it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxLaidMpdu {
    /// The MPDU's bytes, without the MIC and the FCS the MAC appends.
    pub length: usize,
    /// The MIC the MAC appends.
    pub hardware_mic_length: usize,
}

impl<K: TxDescriptorsKey<N>, R: Copy, const N: usize> TxLanes<K, R, N> {
    /// The key's table, projected in the space `S`, built in `place`:
    /// every descriptor zero but its buffer word, the floor address of its
    /// buffer in `arena`; every lane off.
    ///
    /// # Errors
    ///
    /// [`TxTableRefused`]: the table was claimed before, or it has no DMA
    /// address in `S` (nothing was written).
    pub fn claim<'p, S: DmaSpace, const BYTES: usize>(
        place: &'p mut MaybeUninit<Self>,
        arena: &Arena<K::Brand, BYTES>,
    ) -> Result<Occupied<'p, Self>, TxTableRefused> {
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
        for at in Index::<N>::every() {
            let descriptor = at.entry(&descriptors.at);
            descriptor.clear();
            descriptor
                .layout()
                .buffer()
                .write(WifiTxDmaDescriptorBuffer::ZERO.with_address(arena.floor_address(at)));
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

    /// Lay the frame `mpdu` out in `handle`'s buffer from its floor, its
    /// entry first and the MPDU after it: the entry written (its length,
    /// `entry`'s fields, the rest zero), the bytes after the MPDU up to the
    /// capacity zeroed, and the buffer's descriptor given its control word
    /// (capacity, transfer, owned, last). The link is the send's.
    ///
    /// # Errors
    ///
    /// [`TxLayRefused`]: why, with the handle, before any write but the
    /// layout's own refusal: the frame does not fit the buffer, or the
    /// capacity is wider than its field.
    pub fn lay<const BYTES: usize>(
        &self,
        arena: &Arena<K::Brand, BYTES>,
        mut handle: Handle<K::Brand>,
        mpdu: TxLaidMpdu,
        entry: TxEntry,
        capacity: TxCapacity,
    ) -> Result<TxLaid<K::Brand>, TxLayRefused<K::Brand>> {
        let laid = TxFrame::lay_out(
            arena.whole_mut(&mut handle),
            mpdu.length,
            mpdu.hardware_mic_length,
            entry,
            capacity,
        )
        .map_err(TxHoldRefused::Frame)
        .and_then(|frame| {
            tx_owned_word(frame.descriptor_capacity(), frame.transfer_length())
                .ok_or(TxHoldRefused::Capacity)
        });
        let word = match laid {
            Ok(word) => word,
            Err(refused) => return Err(TxLayRefused { refused, handle }),
        };
        handle
            .index::<N>()
            .entry(&self.descriptors.at)
            .layout()
            .control()
            .write(word);
        Ok(TxLaid { handle })
    }

    /// What may be written in a laid frame while the lanes are lent to a
    /// step: a value of its own, for a frame that came back from the air
    /// while the lanes settle its chain.
    pub fn laid_access(&self) -> TxLaidAccess<K, N> {
        TxLaidAccess {
            descriptors: self.descriptors,
            _key: PhantomData,
        }
    }

    /// Write `publication`'s fields into a laid frame's entry, lend its
    /// buffer and put its lane on `queue`'s chain with `record`: its index.
    fn lend<const BYTES: usize>(
        &mut self,
        arena: &Arena<K::Brand, BYTES>,
        queue: MacTxQueueIndex,
        frame: (TxLaid<K::Brand>, R),
        publication: TxPublication,
    ) -> Index<N> {
        let (TxLaid { mut handle }, record) = frame;
        let mut entry = WifiTxMetadataEntryMut::new(arena.at_mut::<0, TX_ENTRY_BYTES>(&mut handle));
        let control = entry.control().with_single_assigned(publication.single);
        let delimiters = entry.delimiters().with_deli_num(publication.delimiters);
        entry.set_control(control);
        entry.set_delimiters(delimiters);
        let span = handle.span();
        let (index, _address) = arena.lend(handle);
        let at = index.index::<N>();
        // A held buffer's lane is off; it goes on with the lending.
        *at.slot(&mut self.lanes) = Lane::On {
            queue,
            record,
            span,
        };
        at
    }

    /// Link `from` to `to` on the descriptor's side: its one link word.
    fn link_word(&self, from: Index<N>, to: Option<Index<N>>) {
        let next = to.map(|to| *to.entry(&self.addresses));
        from.entry(&self.descriptors.at)
            .layout()
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// Every buffer on `queue`'s chain back by `observation`'s release to
    /// `each`, laid as it was, with its record, in the buffers' order; each
    /// lane off. The walk takes the arena's count of steps.
    fn release<const BYTES: usize>(
        &mut self,
        arena: &Arena<K::Brand, BYTES>,
        observation: Ended,
        queue: MacTxQueueIndex,
        mut each: impl FnMut(TxLaid<K::Brand>, R),
    ) {
        for at in Index::<N>::every() {
            let lane = at.slot(&mut self.lanes);
            let Lane::On {
                queue: on,
                record,
                span,
            } = *lane
            else {
                continue;
            };
            if on != queue {
                continue;
            }
            *lane = Lane::Off;
            let index = BufferIndex::of(at);
            #[expect(unsafe_code, reason = "the transmit chain's one release proof")]
            // SAFETY: `observation` names how `queue` let its chain go, each
            // after the hardware's last access to it: `Detached`, the
            // completion taken and the detach read ENABLE and VALID clear
            // (`HW_WIFIMAC_TX_DETACH_RELEASES_20261218`); `Aborted`, the
            // vendor's abort found VALID set and disabled the queue
            // (`HW_WIFIMAC_TX_ABORT_VALID_RELEASES_20261218`); `Reset`, the
            // MAC block's reset after a stop ended every queue's chain
            // (`HW_WIFIMAC_RESET_TX_CHAIN_UNCHANGED_20261118`,
            // `HW_WIFIMAC_STOP_RESET_TX_CHAIN_UNCHANGED_20261220`). Each is
            // made only where that was observed, from the view of `queue`. A
            // lane is on `queue`'s chain only while its buffer is lent by a
            // send on `queue`, and it goes off here, so each lending is
            // released once. The MAC only reads a transmit buffer: its bytes
            // are the CPU's as they were lent, over the span the handle had.
            // Not held by a type: the lanes (this module's) and that the
            // observation is of the opening the chain was sent in (step 13).
            let released = unsafe { Released::assume(index, span) };
            let (Ended::Detached | Ended::Aborted | Ended::Reset) = observation;
            each(
                TxLaid {
                    handle: arena.reclaim(released),
                },
                record,
            );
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

/// The queue's air: the chain named by its first frame's record.
#[derive(Clone, Copy)]
enum Air<R> {
    Free,
    Sending(R),
    Ended(R, MacTxCompletionObservation),
}

/// Queue `Q` whose frames carry the record `R`: its air alone.
pub struct TxQueueDevice<Q: TxQueue, R> {
    air: Air<R>,
    _queue: PhantomData<fn() -> Q>,
}

/// The device's air now: one view a state.
pub enum TxAirNow<'d, Q: TxQueue, R> {
    /// No chain on the air.
    Free(TxFree<'d, Q, R>),
    /// A chain on the air.
    OnAir(TxOnAir<'d, Q, R>),
    /// The chain ended, with its completion.
    Ended(TxEnded<'d, Q, R>, MacTxCompletionObservation),
}

/// The free air's view.
pub struct TxFree<'d, Q: TxQueue, R> {
    air: &'d mut Air<R>,
    _queue: PhantomData<fn() -> Q>,
}

/// The view of a chain on the air: the air and its first frame's record.
pub struct TxOnAir<'d, Q: TxQueue, R> {
    air: &'d mut Air<R>,
    first: R,
    _queue: PhantomData<fn() -> Q>,
}

/// The view of the ended chain.
pub struct TxEnded<'d, Q: TxQueue, R> {
    air: &'d mut Air<R>,
    first: R,
    _queue: PhantomData<fn() -> Q>,
}

/// What the abort of the chain on the air gave.
pub enum TxAborted<'d, Q: TxQueue, R> {
    /// VALID was set: the queue disabled, every frame back, the air free.
    Released(TxFree<'d, Q, R>),
    /// VALID was clear: the chain is on the air; its completion ends it.
    OnAir(TxOnAir<'d, Q, R>),
    /// A timeout-edge abort found no edge: nothing was written.
    NoEdge(TxOnAir<'d, Q, R>),
}

/// What a send writes into each frame's entry: the publication's fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxPublication {
    /// `SINGLE`: the HE single-MPDU container.
    pub single: bool,
    /// `DELI_NUM`: each subframe's delimiters beyond one, in an aggregate.
    pub delimiters: u8,
}

/// A send's frames: the first and the rest, each laid with its record.
pub struct TxFrames<B: Brand, R, I> {
    /// The PPDU's first frame.
    pub first: (TxLaid<B>, R),
    /// The frames after it, in their order.
    pub rest: I,
}

impl<Q: TxQueue, R: Copy> TxQueueDevice<Q, R> {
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
    pub fn now(&mut self) -> TxAirNow<'_, Q, R> {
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
    pub fn stop<'p, K: TxDescriptorsKey<N>, const N: usize, const BYTES: usize>(
        device: Occupied<'p, Self>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        reset: &TxStopReset,
        each: impl FnMut(TxLaid<K::Brand>, R),
    ) -> (&'p mut MaybeUninit<Self>, TxIdle<Q>) {
        let TxStopReset { .. } = reset;
        let (device, place) = Occupied::vacate(device);
        match device.air {
            Air::Free => {}
            Air::Sending(_) | Air::Ended(..) => {
                lanes.release(arena, Ended::Reset, Q::INDEX, each);
            }
        }
        (place, TxIdle::new())
    }
}

impl<'d, Q: TxQueue, R: Copy> TxFree<'d, Q, R> {
    /// Put `frames` on the air as one PPDU with `program`: each frame's
    /// entry given `publication`'s fields, its buffer lent, its lane on the
    /// queue's chain with its record, the link word of the frame before it
    /// written (zero for the last), then the queue published at the first
    /// frame's descriptor.
    pub fn send<K, M, const N: usize, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        program: MacTxProgram,
        publication: TxPublication,
        frames: TxFrames<K::Brand, R, impl Iterator<Item = (TxLaid<K::Brand>, R)>>,
    ) -> TxOnAir<'d, Q, R>
    where
        K: TxDescriptorsKey<N>,
        M: MacPlacement,
    {
        let TxFrames { first, rest } = frames;
        let record = first.1;
        let head = lanes.lend(arena, Q::INDEX, first, publication);
        let mut before = head;
        for frame in rest {
            let at = lanes.lend(arena, Q::INDEX, frame, publication);
            lanes.link_word(before, Some(at));
            before = at;
        }
        lanes.link_word(before, None);
        mac.registers()
            .start_chain_mac_tx(Q::INDEX, *head.entry(&lanes.addresses), program);
        *self.air = Air::Sending(record);
        TxOnAir {
            air: self.air,
            first: record,
            _queue: PhantomData,
        }
    }
}

impl<'d, Q: TxQueue, R: Copy> TxOnAir<'d, Q, R> {
    /// The chain's first frame's record.
    pub fn first(&self) -> R {
        self.first
    }

    /// The chain's end, if the MAC reports it: the queue's completion
    /// taken and acknowledged.
    ///
    /// # Errors
    ///
    /// The view back: no end yet.
    pub fn ended<M: MacPlacement>(
        self,
        mac: &mut WifiMacHal<'_, M>,
    ) -> Result<(TxEnded<'d, Q, R>, MacTxCompletionObservation), Self> {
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
    pub fn abort<K, M, C, const N: usize, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        cause: MacTxAbortCause,
        counter: &C,
        each: impl FnMut(TxLaid<K::Brand>, R),
    ) -> TxAborted<'d, Q, R>
    where
        K: TxDescriptorsKey<N>,
        M: MacPlacement,
        C: SettleCounter + ?Sized,
    {
        match mac
            .registers()
            .abort_mac_tx(Q::INDEX, cause, counter, |_aborted| ())
        {
            MacTxAbortOutcome::Aborted(()) => {
                lanes.release(arena, Ended::Aborted, Q::INDEX, each);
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

impl<'d, Q: TxQueue, R: Copy> TxEnded<'d, Q, R> {
    /// The chain's first frame's record.
    pub fn first(&self) -> R {
        self.first
    }

    /// Detach the queue, then give every frame of the chain back to `each`,
    /// laid as it was, with its record, in the buffers' order; the air free.
    ///
    /// # Errors
    ///
    /// [`MacTxDetachStuck`] with the view: ENABLE or VALID still set after
    /// the detach, which the hardware must not do; nothing given back, every
    /// record kept on its lane, the air still ended (a later settlement
    /// detaches again), for the caller's indication; the stop's reset gives
    /// the chain back.
    pub fn settle<K, M, const N: usize, const BYTES: usize>(
        self,
        mac: &mut WifiMacHal<'_, M>,
        lanes: &mut TxLanes<K, R, N>,
        arena: &Arena<K::Brand, BYTES>,
        each: impl FnMut(TxLaid<K::Brand>, R),
    ) -> Result<TxFree<'d, Q, R>, (MacTxDetachStuck, Self)>
    where
        K: TxDescriptorsKey<N>,
        M: MacPlacement,
    {
        if let Err(stuck) = mac.registers().detach_completed_mac_tx(Q::INDEX) {
            return Err((stuck, self));
        }
        lanes.release(arena, Ended::Detached, Q::INDEX, each);
        *self.air = Air::Free;
        Ok(TxFree {
            air: self.air,
            _queue: PhantomData,
        })
    }
}
