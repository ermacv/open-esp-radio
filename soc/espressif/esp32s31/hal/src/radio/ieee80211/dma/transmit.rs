//! A transmit installation's descriptors and the rooms of its frames: the atoms a port's
//! device writes them by.
//!
//! A place of the installation is a descriptor ([`TxTable`]), claimed once
//! ([`TxInstallation::claim`]). The buffers are an arena's: a frame lies in a room ([`TxRoom`]),
//! which is one of them held whole by its owner, and any room serves any place. So a buffer that
//! the receive ring gave out can be sent from, and one that was sent from can go to the ring, where
//! both have one arena. The MAC only reads a
//! transmit buffer (HW_WIFIMAC_TX_BUFFER_UNCHANGED_20261223) and its descriptor
//! (HW_WIFIMAC_TX_DESCRIPTOR_CONTROL_KEPT_20261221,
//! HW_WIFIMAC_TX_DETACH_RELEASES_20261218); which frames it reads, and that no borrow
//! of them is held then, is the order of the device that owns the installation.
//!
//! A buffer's octets, whichever way its frame goes: the transmit entry in the last two words of the
//! receive header's room, the MPDU where a received one lies ([`FRAME_AT`]), then the
//! MIC and FCS room.
//!
//! What each atom writes:
//! - a lay ([`TxInstallation::lay`]): the MIC and FCS room after the MPDU, which its
//!   owner wrote, zeroed, the entry (`MPDU_LEN`, every other bit zero), and of the place's
//!   descriptor the buffer word (the entry's address) and the
//!   control word (size the whole buffer, length the transfer, owned, last);
//! - a rewrite ([`TxRoom::laid`]): the MPDU's bytes its writer changes;
//! - a publication ([`TxRoom::publish`]): the entry's fields of the
//!   PPDU a frame goes in;
//! - a link ([`TxInstallation::link`]): a descriptor's link word, zero for
//!   a chain's last.

use core::mem::MaybeUninit;

use oer_ip_espressif_wifi_mac_block::{
    TX_CCMP_MIC_BYTES, TX_FCS_BYTES, TX_TAIL_BYTES, TxMic, TxPsdu,
};
use oer_portable_memory_dma::{
    arena::{Arena, Brand, Keeps, Whole},
    placed::Placed,
};
use oer_portable_memory_placement::Occupied;
use oer_portable_values_bounded::{Index, Length};

use crate::layouts::{
    DmaRef, DmaWindow, WifiTxDmaDescriptor, WifiTxDmaDescriptorBuffer, WifiTxDmaDescriptorControl,
    WifiTxDmaDescriptorNext, WifiTxMetadataEntry, WifiTxMetadataEntryMut,
};
use oer_ip_espressif_wifi_mac_block::receive::{FLOOR, FRAME_AT};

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

/// The entry's bytes before a buffer's MPDU.
pub const TX_ENTRY_BYTES: usize = WifiTxMetadataEntry::SIZE;

const _: () = {
    if FLOOR + TX_ENTRY_BYTES != FRAME_AT {
        panic!("the entry lies between the floor and the frame");
    }
};

/// The descriptors of `N` places. Declared by the image with the layout's `dma_static!`.
pub type TxTable<const N: usize> = [WifiTxDmaDescriptor; N];

/// A frame's room, its owner's: a buffer of the arena of `B` held whole, for an MPDU of at most
/// `BYTES` octets. Two words.
///
/// A buffer of another arena is none of the installation's:
///
/// ```compile_fail,E0308
/// use oer_ip_espressif_wifi_mac_block::TxMic;
/// use oer_portable_memory_dma::arena::Brand;
/// use oer_portable_values_bounded::{Index, Length};
/// use oer_soc_espressif_esp32s31_hal::layouts::DmaWindow;
/// use oer_soc_espressif_esp32s31_hal::radio::ieee80211::dma::transmit::{TxInstallation, TxRoom};
/// fn of_another<A: Brand<Window = DmaWindow>, B: Brand<Window = DmaWindow>>(
///     installation: &mut TxInstallation<A, 512, 2, 52>,
///     room: &mut TxRoom<B, 512, 52>,
/// ) {
///     installation.lay(Index::FIRST, room, TxMic::None, Length::ZERO);
/// }
/// ```
pub struct TxRoom<B: Brand, const PLACE: usize, const BYTES: usize>(Whole<B, PLACE>);

impl<B: Brand<Window = DmaWindow>, const PLACE: usize, const BYTES: usize> TxRoom<B, PLACE, BYTES> {
    /// The room of the buffer `whole`.
    pub const fn of(whole: Whole<B, PLACE>) -> Self {
        const {
            if B::FLOOR != FLOOR {
                panic!("a buffer's floor is the MAC's");
            }
            if BYTES != super::longest_mpdu(B::SIZE) {
                panic!("a room is a whole buffer: its longest MPDU is the buffer's");
            }
        }
        Self(whole)
    }

    /// MEASURE: all of the buffer above its floor.
    pub fn whole_mut(&mut self) -> &mut [u8] {
        self.0.bytes_mut()
    }

    /// The entry, then the MPDU's room and the tail's.
    fn parts(&mut self) -> Option<(&mut [u8; TX_ENTRY_BYTES], &mut [u8])> {
        self.0.bytes_mut().split_first_chunk_mut()
    }

    /// The entry as it lies.
    pub fn entry(&self) -> &[u8] {
        self.0.bytes().get(..TX_ENTRY_BYTES).unwrap_or(&[])
    }

    /// The MPDU's room as it lies, and the MIC's and the FCS's behind it.
    pub fn octets(&self) -> &[u8] {
        self.0.bytes().get(TX_ENTRY_BYTES..).unwrap_or(&[])
    }

    /// The MPDU of the frame laid here, which no chain holds, for its
    /// writer to change: as long as it was laid, by its lay's answer `psdu`.
    pub fn laid(&mut self, psdu: TxPsdu<BYTES>) -> &mut [u8] {
        self.as_mut()
            .get_mut(..psdu.mpdu().get())
            .unwrap_or(&mut [])
    }

    /// Write `publication`'s fields into the entry of the frame laid here, which no chain holds.
    pub fn publish(&mut self, publication: TxPublication) {
        // Not a case: a buffer has an entry's octets above its floor.
        let Some((entry, _)) = self.parts() else {
            return;
        };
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
}

impl<B: Brand<Window = DmaWindow>, const PLACE: usize, const BYTES: usize> AsMut<[u8]>
    for TxRoom<B, PLACE, BYTES>
{
    /// The MPDU's room.
    fn as_mut(&mut self) -> &mut [u8] {
        let mpdu = TX_ENTRY_BYTES..TX_ENTRY_BYTES + BYTES;
        self.0.bytes_mut().get_mut(mpdu).unwrap_or(&mut [])
    }
}

impl<B: Brand, const PLACE: usize, const BYTES: usize> Keeps<B, PLACE> for TxRoom<B, PLACE, BYTES> {
    const FROM: usize = TX_ENTRY_BYTES;
    fn whole(&mut self) -> &mut Whole<B, PLACE> {
        &mut self.0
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

/// The installation's descriptors, a place's each, with where the hardware reads them, and the arena
/// of its rooms, for its life.
pub struct TxInstallation<B: Brand, const PLACE: usize, const N: usize, const BYTES: usize> {
    arena: Arena<B, PLACE>,
    descriptors: &'static [WifiTxDmaDescriptor; N],
    /// Where the hardware reads the descriptors.
    at: DmaRef<[WifiTxDmaDescriptor; N]>,
}

impl<B: Brand<Window = DmaWindow>, const PLACE: usize, const N: usize, const BYTES: usize>
    TxInstallation<B, PLACE, N, BYTES>
{
    /// The installation over `table`, built in `into`, for rooms of `arena`: every descriptor is
    /// zero.
    pub fn claim(
        into: &mut MaybeUninit<Self>,
        arena: Arena<B, PLACE>,
        table: Placed<TxTable<N>>,
    ) -> Occupied<'_, Self> {
        let (descriptors, at) = table.into_parts();
        for descriptor in &*descriptors {
            descriptor.buffer().write(WifiTxDmaDescriptorBuffer::ZERO);
            descriptor.next().write(WifiTxDmaDescriptorNext::ZERO);
            descriptor.control().write(WifiTxDmaDescriptorControl::ZERO);
        }
        Occupied::fill(
            into,
            Self {
                arena,
                descriptors,
                at,
            },
        )
    }

    /// Lay the frame whose MPDU of `length` octets is written in `room` at the place `at`, which
    /// no chain holds; the MAC appends `mic` and the FCS.
    /// Answers the PSDU, which a program's length is made of.
    pub fn lay(
        &mut self,
        at: Index<N>,
        room: &mut TxRoom<B, PLACE, BYTES>,
        mic: TxMic,
        length: Length<BYTES>,
    ) -> TxPsdu<BYTES> {
        let reads = self.arena.read_at(&room.0);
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
        // Not a case: a buffer has an entry's octets above its floor.
        if let Some((entry, octets)) = room.parts() {
            // The MIC and FCS room after the MPDU zeroed: it goes on into the tail. The MAC computes
            // both: with 0xdd there every single frame came whole at 54 Mb/s
            // (`HW_WIFIMAC_TRANSMIT_FROM_RECEIVE_BUFFER_20261224`). No aggregate, HT or HE frame was
            // sent so, and these octets are another frame's, so they are cleared.
            let added = psdu.get().saturating_sub(length.get());
            for octet in octets.iter_mut().skip(length.get()).take(added) {
                *octet = 0;
            }
            // Every bit the entry does not name is zero, as the vendor's prepend
            // leaves it.
            entry.fill(0);
            let mut written = WifiTxMetadataEntryMut::new(entry);
            let control = written.control().with_mpdu_len(psdu.into());
            written.set_control(control);
        }
        let whole = Length::<BYTES>::constant::<BYTES>()
            .after::<{ TX_ENTRY_BYTES + TX_TAIL_BYTES }, FIELD>();
        let descriptor = at.entry(self.descriptors);
        descriptor
            .buffer()
            .write(WifiTxDmaDescriptorBuffer::ZERO.with_address(reads));
        descriptor.control().write(
            WifiTxDmaDescriptorControl::ZERO
                .with_size(whole.into())
                .with_length(transfer.into())
                .with_tx_last()
                .with_tx_owned(),
        );
        TxPsdu::of(length, mic)
    }

    /// Link `from`, which no chain holds, to `to` on the descriptor's
    /// side: its one link word, zero for a chain's last.
    pub fn link(&mut self, from: Index<N>, to: Option<Index<N>>) {
        let next = to.map(|to| self.at.element(to));
        from.entry(self.descriptors)
            .next()
            .write(WifiTxDmaDescriptorNext::ZERO.with_address(next));
    }

    /// The place whose descriptor `at`'s link word names, for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn next(&self, at: Index<N>) -> Option<Index<N>> {
        let next = at.entry(self.descriptors).next().read();
        Index::every().find(|to| {
            next == WifiTxDmaDescriptorNext::ZERO.with_address(Some(self.at.element(*to)))
        })
    }

    /// MEASURE: the three words of the descriptor at `at`, exchanged for `words`.
    #[expect(
        unsafe_code,
        reason = "a measurement: raw words over a descriptor that no chain holds"
    )]
    pub fn exchange(&mut self, at: Index<N>, words: [u32; 3]) -> [u32; 3] {
        const {
            if size_of::<WifiTxDmaDescriptor>() != 12 {
                panic!("a descriptor has three words");
            }
        }
        let first = core::ptr::from_ref(at.entry(self.descriptors))
            .cast::<u32>()
            .cast_mut();
        let mut next = 0_usize;
        words.map(|word| {
            // SAFETY: `next` is below three, the descriptor's words; the descriptors are the
            // installation's and are reached by volatile accesses alone.
            let was = unsafe {
                let place = first.add(next);
                let was = place.read_volatile();
                place.write_volatile(word);
                was
            };
            next = next.wrapping_add(1);
            was
        })
    }

    /// The address of the descriptor at `at`: a chain's head for a start.
    pub fn head(&self, at: Index<N>) -> DmaRef<WifiTxDmaDescriptor> {
        self.at.element(at)
    }
}
