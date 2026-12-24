//! What each atom of the installation writes.

extern crate std;

use core::mem::MaybeUninit;
use oer_ip_espressif_wifi_mac_block::{TX_TAIL_BYTES, TxMic};
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_memory_placement::Occupied;
use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_portable_values_bounded::{Index, Length};

use super::{
    TxBuffer, TxContainer, TxExtraDelimiters, TxInstallation, TxPlace, TxPublication, TxRoom,
};
use crate::layouts::WifiTxMetadataEntry;
use oer_portable_memory_dma::placed::Placed;

const COUNT: usize = 4;
const BYTES: usize = 64;
const MPDU: usize = 24;

type Installation = TxInstallation<COUNT, BYTES>;

/// The rooms the claim gave, each at its buffer's index.
type Rooms = Vec<TxRoom<COUNT, BYTES>>;

fn installation() -> (Occupied<'static, Installation>, Rooms) {
    let place: &'static ZeroedStatic<TxPlace<COUNT, BYTES>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let place = Placed::host(place.try_take().expect("the first take"));
    let into: &'static mut MaybeUninit<Installation> = Box::leak(Box::new(MaybeUninit::uninit()));
    let mut rooms = Rooms::new();
    let installation = Installation::claim(into, place, |room| {
        assert_eq!(
            room.buffer().get(),
            rooms.len(),
            "each once, in their order"
        );
        rooms.push(room);
    });
    assert_eq!(rooms.len(), COUNT);
    (installation, rooms)
}

/// An MPDU of [`MPDU`] bytes, each `byte`, written in `room`, whose every byte
/// was `0xee` before: its length.
fn frame(room: &mut TxRoom<COUNT, BYTES>, byte: u8) -> Length<BYTES> {
    let bytes = room.as_mut();
    assert_eq!(bytes.len(), BYTES, "the MPDU's room, without its tail");
    bytes.fill(0xee);
    bytes[..MPDU].fill(byte);
    Length::constant::<MPDU>()
}

/// Each descriptor's three words.
fn words(installation: &Installation) -> Vec<(u32, u32, u32)> {
    installation
        .descriptors
        .iter()
        .map(|descriptor| {
            (
                descriptor.control().read().word(),
                descriptor.buffer().read().address(),
                descriptor.next().read().address(),
            )
        })
        .collect()
}

use oer_portable_machine_mmio::LayoutWord;

#[test]
fn the_claim_writes_each_buffer_word_once_and_a_lay_writes_its_entry_and_control_word() {
    let (mut installation, mut rooms) = installation();
    let stride = u32::try_from(size_of::<TxBuffer<BYTES>>()).unwrap();
    assert_eq!(stride as usize, 8 + BYTES + TX_TAIL_BYTES);
    let claimed = words(&installation);
    let first = claimed[0].1;
    for (at, (control, buffer, next)) in claimed.iter().enumerate() {
        assert_eq!((*control, *next), (0, 0));
        assert_eq!(*buffer, first + stride * u32::try_from(at).unwrap());
    }
    // The hardware's way from the first buffer to the first descriptor is the
    // memory's own.
    let descriptors = installation.head(Index::FIRST).address().get();
    let way = |to: usize, from: usize| to.wrapping_sub(from) as u32;
    assert_eq!(
        descriptors.wrapping_sub(first),
        way(
            core::ptr::from_ref(installation.descriptors).addr(),
            core::ptr::from_ref(&*installation.entries[0]).addr()
        )
    );
    for (at, byte) in Index::<COUNT>::every().zip(1_u8..) {
        let mic = if byte % 2 == 0 {
            TxMic::Ccmp128
        } else {
            TxMic::None
        };
        let room = &mut rooms[at.get()];
        let length = frame(room, byte);
        installation.lay(room, mic, length);
    }
    for (at, (control, buffer, next)) in words(&installation).iter().enumerate() {
        let mic = if at % 2 == 1 { 8 } else { 0 };
        let word = Index::<COUNT>::residue(at)
            .entry(installation.descriptors)
            .control()
            .read();
        assert_eq!(*control, word.word());
        assert_eq!(
            usize::from(word.size()),
            8 + BYTES + TX_TAIL_BYTES,
            "the whole buffer"
        );
        assert_eq!(
            usize::from(word.length()),
            8 + MPDU + mic + 4,
            "the transfer"
        );
        assert!(word.tx_owned() && word.tx_last());
        assert_eq!(*buffer, claimed[at].1, "the buffer word is the claim's");
        assert_eq!(*next, 0, "no link before a send");
    }
    for (at, (room, byte)) in rooms.iter().zip(1_u8..).enumerate() {
        let buffer = room.bytes();
        let mic = if at % 2 == 1 { 8 } else { 0 };
        let entry = WifiTxMetadataEntry::new(installation.entries[at]);
        assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + mic + 4);
        assert!(!entry.control().single());
        assert_eq!(entry.delimiters().deli_num(), 0);
        assert_eq!(&buffer.mpdu[..MPDU], &[byte; MPDU]);
        assert!(
            buffer.mpdu[MPDU..MPDU + mic + 4].iter().all(|&b| b == 0),
            "the MIC and FCS room"
        );
        assert!(
            buffer.mpdu[MPDU + mic + 4..].iter().all(|&b| b == 0xee),
            "nothing past the room is written"
        );
    }
}

#[test]
fn the_room_of_a_frame_at_its_longest_reaches_into_the_tail() {
    let (mut installation, mut rooms) = installation();
    rooms[0].as_mut().fill(7);
    let length = Length::constant::<BYTES>();
    installation.lay(&mut rooms[0], TxMic::Ccmp128, length);
    let buffer = rooms[0].bytes();
    assert_eq!(buffer.mpdu, [7; BYTES]);
    assert_eq!(buffer.tail, [0; TX_TAIL_BYTES]);
    let word = installation.descriptors[0].control().read();
    assert_eq!(usize::from(word.length()), 8 + BYTES + TX_TAIL_BYTES);
}

#[test]
fn a_publication_writes_its_entry_fields_and_keeps_the_length() {
    let (mut installation, mut rooms) = installation();
    let length = frame(&mut rooms[0], 1);
    installation.lay(&mut rooms[0], TxMic::None, length);
    installation.publish(
        Index::FIRST,
        TxPublication {
            container: TxContainer::HeSingleMpdu,
            delimiters: TxExtraDelimiters::new(3),
        },
    );
    let entry = WifiTxMetadataEntry::new(installation.entries[0]);
    assert!(entry.control().single());
    assert_eq!(entry.delimiters().deli_num(), 3);
    assert_eq!(entry.delimiters().cbw40_deli_num(), 3);
    assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + 4);
    installation.publish(Index::FIRST, TxPublication::default());
    let entry = WifiTxMetadataEntry::new(installation.entries[0]);
    assert!(!entry.control().single());
    assert_eq!(entry.delimiters().deli_num(), 0);
    assert_eq!(entry.delimiters().cbw40_deli_num(), 0);
}

#[test]
fn a_link_writes_the_next_descriptor_s_address_and_the_last_link_zero() {
    let (mut installation, _) = installation();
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
fn a_rewrite_lends_the_mpdu_and_leaves_the_entry_and_the_control_word() {
    let (mut installation, mut rooms) = installation();
    let length = frame(&mut rooms[0], 2);
    let psdu = installation.lay(&mut rooms[0], TxMic::None, length);
    let before = words(&installation);
    let entry = *installation.entries[0];
    let mpdu = rooms[0].laid(psdu);
    assert_eq!(mpdu.len(), MPDU, "what was laid, not the room");
    mpdu[1] |= 0x08;
    assert_eq!(rooms[0].bytes().mpdu[1], 2 | 0x08);
    assert_eq!(*installation.entries[0], entry);
    assert_eq!(words(&installation), before);
}

#[test]
fn a_buffer_s_bytes_are_its_entry_its_mpdu_and_its_tail_as_they_lie() {
    let (mut installation, mut rooms) = installation();
    let second = Index::<COUNT>::residue(1);
    let length = frame(&mut rooms[1], 3);
    let psdu = installation.lay(&mut rooms[1], TxMic::Ccmp128, length);
    let mpdu = rooms[1].laid(psdu);
    assert_eq!(mpdu.len(), MPDU, "without the MIC's room");
    mpdu[0] = 9;
    let entry = installation.entry(second);
    let bytes = rooms[1].bytes();
    assert_eq!(entry, &*installation.entries[1]);
    assert_eq!(bytes.mpdu[0], 9);
    assert_eq!(bytes.mpdu[1..MPDU], [3; MPDU - 1]);
    // The MIC's room after the MPDU is zeroed by the lay; the rest of the
    // room is the writer's.
    assert_eq!(bytes.mpdu[MPDU..MPDU + 8], [0; 8]);
    assert_eq!(bytes.mpdu[MPDU + 12..], [0xee; BYTES - MPDU - 12]);
    assert_eq!(bytes.tail, [0; TX_TAIL_BYTES]);
    // Another buffer's bytes are its own: untouched.
    let first = rooms[0].bytes();
    assert_eq!(first.mpdu, [0; BYTES]);
    assert_eq!(installation.entry(Index::FIRST), &[0; 8]);
}

/// The hardware may still read a chain as the installation's handle is let go:
/// that drops the installation, and so must give no memory away.
#[test]
fn an_installation_let_go_gives_no_memory_away() {
    assert!(!core::mem::needs_drop::<Installation>());
}
