//! What each atom of the installation writes.

extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_machine_mmio::LayoutWord;
use oer_portable_memory_dma::{arena::ArenaPlace, placed::Placed};
use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_portable_memory_placement::{Occupied, OfOneTest};
use oer_portable_values_bounded::{Index, Length};

use super::*;
use crate::receive::tests::Memory;

const COUNT: usize = 4;
const SIZE: usize = 140;
const PLACE: usize = COUNT * SIZE;
const BYTES: usize = longest_mpdu(SIZE);
const MPDU: usize = 24;

type Installation<B> = TxInstallation<B, PLACE, COUNT, BYTES>;
type Room<B> = TxRoom<B, PLACE, BYTES>;

macro_rules! test_static {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        static $name: oer_portable_memory_dma::placed::DmaStatic<$right, $ty> =
            // SAFETY: the test publishes no address of it to any hardware.
            unsafe { oer_portable_memory_dma::placed::DmaStatic::placed() };
    };
}

/// An installation and its rooms over an arena of the test's own: a brand's place is claimed once.
macro_rules! installation {
    () => {{
        #[expect(unsafe_code, reason = "the tests' placement")]
        mod own {
            oer_portable_memory_placement::own_series! { pub(super) Series; }
            oer_portable_memory_dma::arena! {
                pub(super) Tx: window crate::receive::tests::Memory, count 4, size 140, floor 56,
                    placed by test_static in ".dma.bss.transmit_test",
                        for oer_portable_memory_placement::Own<Series>;
            }
        }
        installation::<own::Tx>()
    }};
}

fn installation<B>() -> (Occupied<'static, Installation<B>>, Vec<Room<B>>)
where
    B: Brand<Window = Memory, Place = ArenaPlace<B, PLACE>, Right: OfOneTest>,
{
    let (arena, fresh) = Arena::<B, PLACE>::claim(B::Right::right());
    let rooms = fresh
        .into_iter()
        .map(|handle| Room::of(arena.whole(handle)))
        .collect();
    let table: &'static ZeroedStatic<TxTable<Memory, COUNT>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let table = Placed::host(table.try_take().expect("the first take"));
    let into = Box::leak(Box::new(MaybeUninit::uninit()));
    (Installation::claim(into, arena, table), rooms)
}

/// An MPDU of [`MPDU`] bytes, each `byte`, written in `room`, whose every byte
/// was `0xee` before: its length.
fn frame<B: Brand<Window = Memory>>(room: &mut Room<B>, byte: u8) -> Length<BYTES> {
    let bytes = room.as_mut();
    assert_eq!(bytes.len(), BYTES, "the MPDU's room, without its tail");
    bytes.fill(0xee);
    bytes[..MPDU].fill(byte);
    Length::constant::<MPDU>()
}

/// Each descriptor's three words.
fn words<B: Brand<Window = Memory>>(installation: &Installation<B>) -> Vec<(u32, u32, u32)> {
    let words = |descriptor: &WifiTxDmaDescriptor<Memory>| {
        (
            descriptor.control().read().word(),
            descriptor.buffer().read().address(),
            descriptor.next().read().address(),
        )
    };
    installation.descriptors.iter().map(words).collect()
}

/// Every room serves every place: a lay writes the place's buffer word with where the room's entry
/// lies, the entry, the control word, and nothing past the MIC's and the FCS's room.
#[test]
fn a_lay_writes_its_rooms_address_its_entry_and_its_control_word() {
    let (mut installation, mut rooms) = installation!();
    assert_eq!(words(&installation), [(0, 0, 0); COUNT], "the claim");
    // The rooms' order turned round: none lies at its own index.
    rooms.reverse();
    let reads: Vec<u32> = rooms
        .iter()
        .map(|room| installation.arena.read_at(&room.0).get())
        .collect();
    for (at, byte) in Index::<COUNT>::every().zip(1_u8..) {
        let mic = match byte % 2 {
            0 => TxMic::Ccmp128,
            _ => TxMic::None,
        };
        let room = &mut rooms[at.get()];
        let length = frame(room, byte);
        installation.lay(at, room, mic, length);
    }
    let buffer = u32::try_from(SIZE).unwrap();
    for (at, (control, reads_at, next)) in words(&installation).iter().enumerate() {
        let behind = if at % 2 == 1 { 12 } else { 4 };
        let word = Index::<COUNT>::residue(at).entry(installation.descriptors);
        let word = word.control().read();
        assert_eq!(*control, word.word());
        assert_eq!(
            usize::from(word.size()),
            TX_ENTRY_BYTES + BYTES + TX_TAIL_BYTES,
            "the whole buffer"
        );
        assert_eq!(
            usize::from(word.length()),
            TX_ENTRY_BYTES + MPDU + behind,
            "the transfer"
        );
        assert!(word.tx_owned() && word.tx_last());
        assert_eq!(*reads_at, reads[at]);
        assert_eq!(*reads_at, reads[0] - buffer * u32::try_from(at).unwrap());
        assert_eq!(*next, 0, "no link before a send");
        let room = &rooms[at];
        let entry = room.entry().try_into().expect("an entry's octets");
        let entry = WifiTxMetadataEntry::new(&entry);
        assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + behind);
        assert!(!entry.control().single());
        assert_eq!(entry.delimiters().deli_num(), 0);
        let octets = room.octets();
        assert_eq!(octets[..MPDU], [u8::try_from(at).unwrap() + 1; MPDU]);
        assert!(octets[MPDU..MPDU + behind].iter().all(|octet| *octet == 0));
        assert!(
            octets[MPDU + behind..BYTES]
                .iter()
                .all(|octet| *octet == 0xee),
            "nothing past the MIC and the FCS is written"
        );
    }
}

#[test]
fn the_room_of_a_frame_at_its_longest_reaches_into_the_tail() {
    let (mut installation, mut rooms) = installation!();
    rooms[0].as_mut().fill(7);
    let length = Length::constant::<BYTES>();
    installation.lay(Index::FIRST, &mut rooms[0], TxMic::Ccmp128, length);
    let (mpdu, tail) = rooms[0].octets().split_at(BYTES);
    assert_eq!(mpdu, [7; BYTES]);
    assert_eq!(tail, [0; TX_TAIL_BYTES]);
    let word = installation.descriptors[0].control().read();
    assert_eq!(
        usize::from(word.length()),
        TX_ENTRY_BYTES + BYTES + TX_TAIL_BYTES
    );
}

#[test]
fn a_publication_writes_its_entry_fields_and_keeps_the_length() {
    let (mut installation, mut rooms) = installation!();
    let room = &mut rooms[0];
    let length = frame(room, 1);
    installation.lay(Index::FIRST, room, TxMic::None, length);
    room.publish(TxPublication {
        container: TxContainer::HeSingleMpdu,
        delimiters: TxExtraDelimiters::new(3),
    });
    let read = |room: &Room<_>| {
        let entry = room.entry().try_into().expect("an entry's octets");
        let entry = WifiTxMetadataEntry::new(&entry);
        (
            entry.control().single(),
            entry.delimiters().deli_num(),
            entry.delimiters().cbw40_deli_num(),
            usize::from(entry.control().mpdu_len()),
        )
    };
    assert_eq!(read(room), (true, 3, 3, MPDU + 4));
    room.publish(TxPublication::default());
    assert_eq!(read(room), (false, 0, 0, MPDU + 4));
}

#[test]
fn a_link_writes_the_next_descriptor_s_address_and_the_last_link_zero() {
    let (mut installation, _) = installation!();
    let second = Index::<COUNT>::residue(1);
    installation.link(Index::FIRST, Some(second));
    installation.link(second, None);
    let linked = words(&installation);
    assert_eq!(linked[0].2, installation.head(second).address().get());
    assert_eq!(linked[1].2, 0);
    // Relinked in another order: the one that linked is the last now.
    installation.link(second, Some(Index::FIRST));
    installation.link(Index::FIRST, None);
    let linked = words(&installation);
    assert_eq!(linked[1].2, installation.head(Index::FIRST).address().get());
    assert_eq!(linked[0].2, 0);
}

#[test]
fn a_rewrite_lends_the_mpdu_as_it_was_laid_and_leaves_the_entry_and_the_descriptor() {
    let (mut installation, mut rooms) = installation!();
    let room = &mut rooms[0];
    let length = frame(room, 2);
    let psdu = installation.lay(Index::FIRST, room, TxMic::Ccmp128, length);
    let before = words(&installation);
    let entry = room.entry().to_vec();
    let mpdu = room.laid(psdu);
    assert_eq!(
        mpdu.len(),
        MPDU,
        "what was laid, not the room nor the MIC's"
    );
    mpdu[1] |= 0x08;
    assert_eq!(room.octets()[1], 2 | 0x08);
    assert_eq!(room.entry(), entry);
    assert_eq!(words(&installation), before);
}

/// The hardware may still read a chain as the installation's handle is let go:
/// that drops the installation, and so must give no memory away.
#[test]
fn an_installation_let_go_gives_no_memory_away() {
    fn drops<B: Brand>(_: &Installation<B>) -> bool {
        core::mem::needs_drop::<Installation<B>>()
    }
    let (installation, _) = installation!();
    assert!(!drops(&installation));
}

#[test]
fn the_mpdu_length_bound_is_the_length_field_width() {
    let bound = u16::try_from(MAX_ENCODED_MPDU_LEN).unwrap_or(u16::MAX);
    assert!(oer_portable_values_bounded::bits::U16::<{ WifiTxDmaDescriptorControl::LENGTH_WIDTH }>::new(bound).is_ok());
    assert!(oer_portable_values_bounded::bits::U16::<{ WifiTxDmaDescriptorControl::LENGTH_WIDTH }>::new(bound + 1).is_err());
}
