//! A transmit installation's buffers and descriptors: the atoms a port's
//! device writes them by.
//!
//! The buffers and their descriptors are one placed value ([`TxPlace`]),
//! claimed once ([`TxInstallation::claim`]). Each buffer has its
//! descriptor, at its index; the descriptor's buffer word is written once,
//! at the claim. The installation keeps the buffers by `&'static mut`, so a
//! buffer's bytes are an ordinary borrow of it. The MAC only reads a
//! transmit buffer (SOURCE: tasks/701, the singles' run of 2026-12-21: no
//! byte of 320 open frames changed through their completions); which
//! frames it reads, and that no borrow of them is held then, is the order
//! of the device that owns the installation.
//!
//! What each atom writes:
//! - a lay ([`TxInstallation::lay`]): the MPDU's bytes (its writer's), the
//!   MIC and FCS room after them zeroed, the entry (`MPDU_LEN`, every other
//!   bit zero) and the descriptor's control word (size the whole buffer,
//!   length the transfer, owned, last);
//! - a rewrite ([`TxInstallation::mpdu`]): the MPDU's bytes its writer
//!   changes;
//! - a publication ([`TxInstallation::publish`]): the entry's fields of the
//!   PPDU a frame goes in;
//! - a link ([`TxInstallation::link`]): a descriptor's link word, zero for
//!   a chain's last.

use core::mem::MaybeUninit;

use oer_portable_memory_dma::DmaLayout;
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::{Index, Length};

use super::descriptor::TxDescriptor;
use super::receive::Unplaced;
use super::space::DmaSpace;
use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorControl,
    WifiTxDmaDescriptorNext, WifiTxMetadataEntry, WifiTxMetadataEntryMut,
};
use crate::system::memory::dma_address::PlacementProjection;
use crate::system::memory::dma_static::Placed;

#[cfg(test)]
mod tests;

/// The largest value of a descriptor's size and length fields and of the
/// entry's `MPDU_LEN`.
const FIELD: usize = WifiTxDmaDescriptorControl::SIZE_MAX as usize;

const _: () = {
    if WifiTxDmaDescriptorControl::LENGTH_MAX != WifiTxDmaDescriptorControl::SIZE_MAX {
        panic!("a descriptor's length and size fields are as wide");
    }
    if crate::layouts::WifiTxMetadataEntryControl::MPDU_LEN_WIDTH
        != WifiTxDmaDescriptorControl::SIZE_WIDTH
    {
        panic!("the entry's MPDU_LEN is as wide as a descriptor's length");
    }
};

/// The MIC the MAC appends after a frame's MPDU, by the frame's cipher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxMic {
    /// An open frame: no MIC.
    None,
    /// CCMP-128: eight octets (IEEE 802.11-2020 12.5.3.2).
    Ccmp128,
}

/// The entry's bytes before a buffer's MPDU.
pub const TX_ENTRY_BYTES: usize = WifiTxMetadataEntry::SIZE;

/// The FCS the MAC appends after the MPDU and its MIC.
pub const TX_FCS_BYTES: usize = 4;

/// The room after a buffer's MPDU: the longest MIC of [`TxMic`] and the
/// FCS the MAC appends.
pub const TX_TAIL_BYTES: usize = TX_CCMP_MIC_BYTES + TX_FCS_BYTES;

/// The octets of a CCMP-128 MIC (IEEE Std 802.11-2020, 12.5.3.2).
pub const TX_CCMP_MIC_BYTES: usize = 8;

/// One transmit buffer: the eight-byte TX metadata entry at its floor, the
/// MPDU's `BYTES` after it, then the MIC and FCS room.
#[repr(C, align(4))]
#[derive(bytemuck::Zeroable)]
pub struct TxBuffer<const BYTES: usize> {
    entry: [u8; TX_ENTRY_BYTES],
    mpdu: [u8; BYTES],
    tail: [u8; TX_TAIL_BYTES],
}

/// The buffers, at their indices.
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxBuffers<const N: usize, const BYTES: usize> {
    at: [TxBuffer<BYTES>; N],
}

impl<const N: usize, const BYTES: usize> DmaLayout for TxBuffers<N, BYTES> {
    type Window = DmaWindow;
}

/// The placed value of a transmit installation: `N` buffers of MPDUs of
/// at most `BYTES` bytes and their descriptors, one a buffer, at its
/// index. Declared by the image with [`dma_static!`](crate::dma_static!).
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxPlace<const N: usize, const BYTES: usize> {
    buffers: TxBuffers<N, BYTES>,
    descriptors: [TxDescriptor; N],
}

/// What a link writes into a frame's entry: the PPDU's fields.
/// The PSDU of a frame in a buffer of `BYTES` octets of MPDU room: the
/// MPDU, its MIC and its FCS, which the MAC adds. At least the FCS and at
/// most [`Self::MAX`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPsdu<const BYTES: usize> {
    mpdu: Length<BYTES>,
    mic: TxMic,
}

impl<const BYTES: usize> TxPsdu<BYTES> {
    /// The longest PSDU of the buffer: its MPDU room and the tail.
    pub const MAX: usize = BYTES + TX_TAIL_BYTES;

    /// The PSDU of an MPDU of `mpdu` octets with `mic`.
    pub const fn of(mpdu: Length<BYTES>, mic: TxMic) -> Self {
        Self { mpdu, mic }
    }

    /// The octets.
    pub const fn octets(self) -> usize {
        // At most the room and the tail: `Self::MAX`.
        self.mpdu
            .get()
            .saturating_add(TX_FCS_BYTES)
            .saturating_add(match self.mic {
                TxMic::None => 0,
                TxMic::Ccmp128 => TX_CCMP_MIC_BYTES,
            })
    }
}

/// A buffer's bytes as they lie ([`TxInstallation::bytes`]).
#[derive(Clone, Copy, Debug)]
pub struct TxBufferBytes<'b, const BYTES: usize> {
    /// The TX metadata entry.
    pub entry: &'b [u8; TX_ENTRY_BYTES],
    /// The MPDU's room.
    pub mpdu: &'b [u8; BYTES],
    /// The MIC and FCS room.
    pub tail: &'b [u8; TX_TAIL_BYTES],
}

/// The entry's fields a publication writes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxPublication {
    /// `SINGLE`: the frame's container.
    pub container: TxContainer,
    /// `DELI_NUM` and `CBW40_DELI_NUM`: the frame's empty delimiters, in an
    /// aggregate. Its last frame has none.
    pub delimiters: TxExtraDelimiters,
}

/// The container a frame is sent in: the entry's `SINGLE`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TxContainer {
    /// An MPDU, or a subframe of an aggregate (`SINGLE` zero).
    #[default]
    Mpdu,
    /// The HE single-MPDU container (`SINGLE` one).
    HeSingleMpdu,
}

/// The count of delimiters a subframe of an aggregate carries beyond one,
/// the empty ones after its MPDU: the entry's eight-bit `DELI_NUM` and
/// `CBW40_DELI_NUM`, every value of which is a count.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TxExtraDelimiters(u8);

impl TxExtraDelimiters {
    /// No delimiter beyond one.
    pub const NONE: Self = Self(0);

    /// `count` delimiters beyond one.
    pub const fn new(count: u8) -> Self {
        Self(count)
    }

    /// The count.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The installation's buffers, their descriptors and the descriptors'
/// addresses, constants made at the claim, for its life.
pub struct TxInstallation<const N: usize, const BYTES: usize> {
    buffers: &'static mut TxBuffers<N, BYTES>,
    descriptors: &'static [TxDescriptor; N],
    addresses: [DmaRef<WifiTxDmaDescriptor>; N],
}

impl<const N: usize, const BYTES: usize> TxInstallation<N, BYTES> {
    /// The installation over `place`, projected in the space `S`, built in
    /// `into`: every descriptor zero but its buffer word, its buffer's
    /// address.
    ///
    /// # Errors
    ///
    /// [`Unplaced`] when the place has no DMA address in `S`: the place
    /// comes back whole, and nothing was written.
    pub fn claim<'p, S: DmaSpace>(
        into: &'p mut MaybeUninit<Self>,
        place: Placed<TxPlace<N, BYTES>>,
    ) -> Result<Occupied<'p, Self>, (Unplaced, Placed<TxPlace<N, BYTES>>)> {
        const {
            if !BYTES.is_multiple_of(4) {
                panic!("a buffer is whole words, without padding");
            }
            match (TX_ENTRY_BYTES + TX_TAIL_BYTES).checked_add(BYTES) {
                Some(whole) if whole <= FIELD => {}
                _ => panic!("a whole buffer fits a descriptor's size field"),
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
        let (place, (addresses, buffers_at)) = match projected {
            Ok(projected) => projected,
            Err((_, place)) => return Err((Unplaced, place)),
        };
        let TxPlace {
            buffers,
            descriptors,
        } = place;
        for at in Index::<N>::every() {
            let descriptor = at.entry(descriptors);
            descriptor.clear();
            descriptor.layout().buffer().write(
                WifiTxDmaDescriptorBuffer::ZERO
                    .with_address(buffers_at.item::<TxBuffer<BYTES>, N>(at)),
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

    /// Lay a frame in `buffer`, which no chain holds: `write` writes its
    /// MPDU and answers its length; the MAC appends `mic` and the FCS.
    /// Answers the PSDU, which a program's length is made of.
    pub fn lay(
        &mut self,
        buffer: Index<N>,
        mic: TxMic,
        write: impl FnOnce(&mut [u8]) -> Length<BYTES>,
    ) -> TxPsdu<BYTES> {
        let TxBuffer { entry, mpdu, tail } = buffer.slot(&mut self.buffers.at);
        let length = write(mpdu);
        // The MPDU with its MIC and FCS, and the transfer with the entry
        // before it, lie within the fields: checked when the constants are
        // chosen.
        let (psdu, transfer) = match mic {
            TxMic::None => (
                length.after::<TX_FCS_BYTES, FIELD>(),
                length.after::<{ TX_ENTRY_BYTES + TX_FCS_BYTES }, FIELD>(),
            ),
            TxMic::Ccmp128 => (
                length.after::<{ TX_CCMP_MIC_BYTES + TX_FCS_BYTES }, FIELD>(),
                length.after::<{ TX_ENTRY_BYTES + TX_CCMP_MIC_BYTES + TX_FCS_BYTES }, FIELD>(),
            ),
        };
        // The MIC and FCS room after the MPDU zeroed: its part in the
        // MPDU's room, then its part in the tail. Both ranges lie in their
        // rooms: the MPDU is at most `BYTES` and the PSDU at most
        // `TX_TAIL_BYTES` past it, so neither `get_mut` answers `None`.
        let end = psdu.get();
        if let Some(room) = mpdu.get_mut(length.get()..end.min(BYTES)) {
            room.fill(0);
        }
        if let Some(room) = tail.get_mut(..end.saturating_sub(BYTES)) {
            room.fill(0);
        }
        let whole = Length::<BYTES>::constant::<BYTES>()
            .after::<{ TX_ENTRY_BYTES + TX_TAIL_BYTES }, FIELD>();
        // Every bit the entry does not name is zero, as the vendor's prepend
        // leaves it.
        entry.fill(0);
        let mut written = WifiTxMetadataEntryMut::new(entry);
        let control = written.control().with_mpdu_len(psdu.into());
        written.set_control(control);
        buffer.entry(self.descriptors).layout().control().write(
            WifiTxDmaDescriptorControl::ZERO
                .with_size(whole.into())
                .with_length(transfer.into())
                .with_tx_last()
                .with_tx_owned(),
        );
        TxPsdu::of(length, mic)
    }

    /// The MPDU of the frame in `buffer`, which no chain holds, for its
    /// writer to change: as long as it was laid, by its lay's answer `psdu`.
    /// The room after it is the MIC's and the FCS's.
    pub fn mpdu(&mut self, buffer: Index<N>, psdu: TxPsdu<BYTES>) -> &mut [u8] {
        psdu.mpdu
            .prefix_mut(&mut buffer.slot(&mut self.buffers.at).mpdu)
    }

    /// Write `publication`'s fields into the entry of the frame in
    /// `buffer`, which no chain holds.
    pub fn publish(&mut self, buffer: Index<N>, publication: TxPublication) {
        let mut entry = WifiTxMetadataEntryMut::new(&mut buffer.slot(&mut self.buffers.at).entry);
        let control = match publication.container {
            TxContainer::Mpdu => entry.control().without_single(),
            TxContainer::HeSingleMpdu => entry.control().with_single(),
        };
        // Both widths' counts alike: a chain goes at one width, whose count
        // its rate gave.
        // SOURCE: the ROM's `ppProcTxSecFrame`, +0x124 and +0x128, stores
        // one count in both octets (`BLOB_LIBPP_TX_METADATA_ENTRY_20261117`).
        let delimiters = entry
            .delimiters()
            .with_deli_num(publication.delimiters.get())
            .with_cbw40_deli_num(publication.delimiters.get());
        entry.set_control(control);
        entry.set_delimiters(delimiters);
    }

    /// Link `from`, which no chain holds, to `to` on the descriptor's
    /// side: its one link word, zero for a chain's last.
    pub fn link(&mut self, from: Index<N>, to: Option<Index<N>>) {
        let next = to.map(|to| to.read(&self.addresses));
        from.entry(self.descriptors)
            .layout()
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// The bytes of `buffer` as they lie: its entry, its MPDU's room and
    /// its tail. The MAC only reads them; a reader that compares them
    /// across a chain's life checks that.
    pub fn bytes(&self, buffer: Index<N>) -> TxBufferBytes<'_, BYTES> {
        let TxBuffer { entry, mpdu, tail } = buffer.entry(&self.buffers.at);
        TxBufferBytes { entry, mpdu, tail }
    }

    /// The buffer whose descriptor `buffer`'s link word names, for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn next(&self, buffer: Index<N>) -> Option<Index<N>> {
        let next = buffer.entry(self.descriptors).layout().next().read();
        Index::every().into_iter().find(|to| {
            next == WifiTxDmaDescriptorNext::ZERO.with_address(Some(to.read(&self.addresses)))
        })
    }

    /// The address of `buffer`'s descriptor: a chain's head for a start.
    pub fn head(&self, buffer: Index<N>) -> DmaRef<WifiTxDmaDescriptor> {
        buffer.read(&self.addresses)
    }
}
