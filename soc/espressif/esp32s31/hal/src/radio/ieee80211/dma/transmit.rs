//! A transmit installation's buffers and descriptors: the atoms a port's
//! device writes them by.
//!
//! The buffers and their descriptors are one placed value ([`TxPlace`]), claimed once
//! ([`TxInstallation::claim`]). Each buffer has its descriptor, at its index, whose
//! buffer word is written once, at the claim. The claim takes the buffers apart: the
//! installation keeps each one's entry, and gives its room out ([`TxRoom`]), an ordinary
//! `&'static mut` that knows its buffer, which its owner hands to the atoms that write it. The MAC only reads a
//! transmit buffer (HW_WIFIMAC_TX_BUFFER_UNCHANGED_20261223) and its descriptor
//! (HW_WIFIMAC_TX_DESCRIPTOR_CONTROL_KEPT_20261221,
//! HW_WIFIMAC_TX_DETACH_RELEASES_20261218); which frames it reads, and that no borrow
//! of them is held then, is the order of the device that owns the installation.
//!
//! What each atom writes:
//! - a lay ([`TxInstallation::lay`]): the MIC and FCS room after the MPDU, which its
//!   owner wrote, zeroed, the entry (`MPDU_LEN`, every other bit zero) and the
//!   descriptor's control word (size the whole buffer, length the transfer, owned, last);
//! - a rewrite ([`TxRoom::laid`]): the MPDU's bytes its writer changes;
//! - a publication ([`TxInstallation::publish`]): the entry's fields of the
//!   PPDU a frame goes in;
//! - a link ([`TxInstallation::link`]): a descriptor's link word, zero for
//!   a chain's last.

use core::mem::MaybeUninit;

use oer_portable_memory_dma::{DmaLayout, placed::Placed};
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::{Index, Length};

use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorControl,
    WifiTxDmaDescriptorNext, WifiTxMetadataEntry, WifiTxMetadataEntryMut,
};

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
    room: TxRoomBytes<BYTES>,
}

/// The octets of a buffer's room.
#[repr(C)]
#[derive(bytemuck::Zeroable)]
pub struct TxRoomBytes<const BYTES: usize> {
    /// The MPDU's octets.
    pub mpdu: [u8; BYTES],
    /// The MIC and FCS room after them, which a lay zeroes.
    pub tail: [u8; TX_TAIL_BYTES],
}

/// A buffer's room, its owner's. It knows its buffer, so a frame written in it
/// is laid under no other buffer's descriptor:
///
/// ```compile_fail,E0451
/// use oer_portable_values_bounded::Index;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::{TxRoom, TxRoomBytes};
/// fn moved(bytes: &'static mut TxRoomBytes<64>) -> TxRoom<2, 64> {
///     TxRoom { buffer: Index::FIRST, bytes }
/// }
/// ```
pub struct TxRoom<const N: usize, const BYTES: usize> {
    buffer: Index<N>,
    bytes: &'static mut TxRoomBytes<BYTES>,
}

impl<const N: usize, const BYTES: usize> TxRoom<N, BYTES> {
    /// The buffer whose room this is.
    pub const fn buffer(&self) -> Index<N> {
        self.buffer
    }

    /// The room's octets as they lie.
    pub const fn bytes(&self) -> &TxRoomBytes<BYTES> {
        self.bytes
    }

    /// The MPDU of the frame laid here, which no chain holds, for its
    /// writer to change: as long as it was laid, by its lay's answer `psdu`.
    pub fn laid(&mut self, TxPsdu(length, _): TxPsdu<BYTES>) -> &mut [u8] {
        length.prefix_mut(&mut self.bytes.mpdu)
    }
}

impl<const N: usize, const BYTES: usize> AsMut<[u8]> for TxRoom<N, BYTES> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes.mpdu
    }
}

impl<const BYTES: usize> DmaLayout for TxBuffer<BYTES> {
    type Window = DmaWindow;
}

/// The placed value of a transmit installation: `N` buffers of MPDUs of
/// at most `BYTES` bytes and their descriptors, one a buffer, at its
/// index. Declared by the image with the layout's `dma_static!`.
pub type TxPlace<const N: usize, const BYTES: usize> =
    ([TxBuffer<BYTES>; N], [WifiTxDmaDescriptor; N]);

/// The PSDU of a frame in a buffer of `BYTES` octets of MPDU room: the
/// MPDU, its MIC and its FCS, which the MAC adds. At least the FCS and at
/// most [`Self::MAX`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxPsdu<const BYTES: usize>(Length<BYTES>, TxMic);

impl<const BYTES: usize> TxPsdu<BYTES> {
    /// The longest PSDU of the buffer: its MPDU room and the tail.
    pub const MAX: usize = BYTES + TX_TAIL_BYTES;

    /// The PSDU of an MPDU of `mpdu` octets with `mic`.
    pub const fn of(mpdu: Length<BYTES>, mic: TxMic) -> Self {
        Self(mpdu, mic)
    }

    /// The octets.
    pub const fn octets(self) -> usize {
        // At most the room and the tail: `Self::MAX`.
        let Self(mpdu, mic) = self;
        let mic = match mic {
            TxMic::None => 0,
            TxMic::Ccmp128 => TX_CCMP_MIC_BYTES,
        };
        mpdu.get().saturating_add(TX_FCS_BYTES).saturating_add(mic)
    }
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

/// The installation's entries, a buffer's each, and their descriptors, with where
/// the hardware reads them, for its life.
pub struct TxInstallation<const N: usize, const BYTES: usize> {
    entries: [&'static mut [u8; TX_ENTRY_BYTES]; N],
    descriptors: &'static [WifiTxDmaDescriptor; N],
    /// Where the hardware reads the descriptors.
    at: DmaRef<[WifiTxDmaDescriptor; N]>,
}

impl<const N: usize, const BYTES: usize> TxInstallation<N, BYTES> {
    /// The installation over `place`, built in `into`: every descriptor zero but
    /// its buffer word, its buffer's address. Each buffer's room is given to
    /// `rooms`, once.
    pub fn claim(
        into: &mut MaybeUninit<Self>,
        place: Placed<TxPlace<N, BYTES>>,
        mut rooms: impl FnMut(TxRoom<N, BYTES>),
    ) -> Occupied<'_, Self> {
        const {
            if !BYTES.is_multiple_of(4) {
                panic!("a buffer is whole words, without padding");
            }
            match (TX_ENTRY_BYTES + TX_TAIL_BYTES).checked_add(BYTES) {
                Some(whole) if whole <= FIELD => {}
                _ => panic!("a whole buffer fits a descriptor's size field"),
            }
        }
        let (buffers, descriptors) = place.split();
        let (buffers, buffers_at) = buffers.into_parts();
        let (descriptors, at) = descriptors.into_parts();
        for buffer in Index::<N>::every() {
            let descriptor = buffer.entry(descriptors);
            let address = buffers_at.element(buffer).address();
            descriptor
                .buffer()
                .write(WifiTxDmaDescriptorBuffer::ZERO.with_address(address));
            descriptor.next().write(WifiTxDmaDescriptorNext::ZERO);
            descriptor.control().write(WifiTxDmaDescriptorControl::ZERO);
        }
        let mut next = 0_usize;
        let entries = buffers.each_mut().map(|TxBuffer { entry, room }| {
            // The buffers in their order: each its own index.
            rooms(TxRoom {
                buffer: Index::residue(next),
                bytes: room,
            });
            next = next.wrapping_add(1);
            entry
        });
        Occupied::fill(
            into,
            Self {
                entries,
                descriptors,
                at,
            },
        )
    }

    /// Lay the frame whose MPDU of `length` octets is written in `room`, whose
    /// buffer no chain holds; the MAC appends `mic` and the FCS.
    /// Answers the PSDU, which a program's length is made of.
    pub fn lay(
        &mut self,
        room: &mut TxRoom<N, BYTES>,
        mic: TxMic,
        length: Length<BYTES>,
    ) -> TxPsdu<BYTES> {
        let TxRoom { buffer, bytes } = room;
        let TxRoomBytes { mpdu, tail } = &mut **bytes;
        let entry = buffer.slot(&mut self.entries);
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
        // The MIC and FCS room after the MPDU zeroed: it goes on into the tail.
        let added = psdu.get().saturating_sub(length.get());
        for octet in mpdu.iter_mut().chain(tail).skip(length.get()).take(added) {
            *octet = 0;
        }
        let whole = Length::<BYTES>::constant::<BYTES>()
            .after::<{ TX_ENTRY_BYTES + TX_TAIL_BYTES }, FIELD>();
        // Every bit the entry does not name is zero, as the vendor's prepend
        // leaves it.
        entry.fill(0);
        let mut written = WifiTxMetadataEntryMut::new(entry);
        let control = written.control().with_mpdu_len(psdu.into());
        written.set_control(control);
        buffer.entry(self.descriptors).control().write(
            WifiTxDmaDescriptorControl::ZERO
                .with_size(whole.into())
                .with_length(transfer.into())
                .with_tx_last()
                .with_tx_owned(),
        );
        TxPsdu::of(length, mic)
    }

    /// Write `publication`'s fields into the entry of the frame in
    /// `buffer`, which no chain holds.
    pub fn publish(&mut self, buffer: Index<N>, publication: TxPublication) {
        let entry = buffer.slot(&mut self.entries);
        let mut entry = WifiTxMetadataEntryMut::new(entry);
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
        let next = to.map(|to| self.at.element(to));
        from.entry(self.descriptors)
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// The entry of `buffer` as it lies.
    pub fn entry(&self, buffer: Index<N>) -> &[u8; TX_ENTRY_BYTES] {
        buffer.entry::<&mut _>(&self.entries)
    }

    /// The buffer whose descriptor `buffer`'s link word names, for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn next(&self, buffer: Index<N>) -> Option<Index<N>> {
        let next = buffer.entry(self.descriptors).next().read();
        Index::every().into_iter().find(|to| {
            next == WifiTxDmaDescriptorNext::ZERO.with_address(Some(self.at.element(*to)))
        })
    }

    /// The address of `buffer`'s descriptor: a chain's head for a start.
    pub fn head(&self, buffer: Index<N>) -> DmaRef<WifiTxDmaDescriptor> {
        self.at.element(buffer)
    }
}
