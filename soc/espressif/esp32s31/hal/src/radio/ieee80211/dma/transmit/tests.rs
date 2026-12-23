//! What each atom of the installation writes.

extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_memory_placement::Occupied;
use oer_portable_memory_placement::zeroed::ZeroedStatic;
use oer_portable_values_bounded::{Index, Length};

use super::{
    TX_TAIL_BYTES, TxBuffer, TxContainer, TxExtraDelimiters, TxInstallation, TxMic, TxPlace,
    TxPublication,
};
use crate::layouts::WifiTxMetadataEntry;
use crate::radio::ieee80211::dma::space::HostDma;
use crate::system::memory::dma_static::Placed;

const COUNT: usize = 4;
const BYTES: usize = 64;
const MPDU: usize = 24;

type Installation = TxInstallation<COUNT, BYTES>;

fn installation() -> Occupied<'static, Installation> {
    let place: &'static ZeroedStatic<TxPlace<COUNT, BYTES>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let place = Placed::host(place.try_take().expect("the first take"));
    let into: &'static mut MaybeUninit<Installation> = Box::leak(Box::new(MaybeUninit::uninit()));
    let Ok(installation) = Installation::claim::<HostDma>(into, place) else {
        panic!("placed")
    };
    installation
}

/// An MPDU of [`MPDU`] bytes, each `byte`, over a buffer whose every byte
/// was `0xee` before.
fn frame(byte: u8) -> impl FnOnce(&mut [u8]) -> Length<BYTES> {
    move |bytes: &mut [u8]| {
        assert_eq!(bytes.len(), BYTES, "the MPDU's room, without its tail");
        bytes.fill(0xee);
        for cell in bytes.iter_mut().take(MPDU) {
            *cell = byte;
        }
        Length::constant::<MPDU>()
    }
}

/// Each descriptor's three words.
fn words(installation: &Installation) -> Vec<(u32, u32, u32)> {
    installation
        .descriptors
        .iter()
        .map(|descriptor| {
            (
                descriptor.word0().word(),
                descriptor.buffer_address(),
                descriptor.next_address(),
            )
        })
        .collect()
}

use oer_portable_machine_mmio::LayoutWord;

#[test]
fn the_claim_writes_each_buffer_word_once_and_a_lay_writes_its_entry_and_control_word() {
    let mut installation = installation();
    let stride = u32::try_from(size_of::<TxBuffer<BYTES>>()).unwrap();
    assert_eq!(stride as usize, 8 + BYTES + TX_TAIL_BYTES);
    let claimed = words(&installation);
    let first = claimed[0].1;
    for (at, (control, buffer, next)) in claimed.iter().enumerate() {
        assert_eq!((*control, *next), (0, 0));
        assert_eq!(*buffer, first + stride * u32::try_from(at).unwrap());
    }
    // The descriptors lie after the buffers in the place.
    assert_eq!(
        installation.head(Index::FIRST).address().get(),
        first + stride * u32::try_from(COUNT).unwrap()
    );
    for (at, byte) in Index::<COUNT>::every().into_iter().zip(1_u8..) {
        let mic = if byte % 2 == 0 {
            TxMic::Ccmp128
        } else {
            TxMic::None
        };
        installation.lay(at, mic, frame(byte));
    }
    for (at, (control, buffer, next)) in words(&installation).iter().enumerate() {
        let mic = if at % 2 == 1 { 8 } else { 0 };
        let word = Index::<COUNT>::residue(at)
            .entry(installation.descriptors)
            .word0();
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
    for (at, (buffer, byte)) in installation.buffers.at.iter().zip(1_u8..).enumerate() {
        let mic = if at % 2 == 1 { 8 } else { 0 };
        let entry = WifiTxMetadataEntry::new(&buffer.entry);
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
    let mut installation = installation();
    installation.lay(Index::FIRST, TxMic::Ccmp128, |bytes| {
        bytes.fill(7);
        Length::constant::<BYTES>()
    });
    let buffer = &installation.buffers.at[0];
    assert_eq!(buffer.mpdu, [7; BYTES]);
    assert_eq!(buffer.tail, [0; TX_TAIL_BYTES]);
    let word = installation.descriptors[0].word0();
    assert_eq!(usize::from(word.length()), 8 + BYTES + TX_TAIL_BYTES);
}

#[test]
fn a_publication_writes_its_entry_fields_and_keeps_the_length() {
    let mut installation = installation();
    installation.lay(Index::FIRST, TxMic::None, frame(1));
    installation.publish(
        Index::FIRST,
        TxPublication {
            container: TxContainer::HeSingleMpdu,
            delimiters: TxExtraDelimiters::new(3),
        },
    );
    let entry = WifiTxMetadataEntry::new(&installation.buffers.at[0].entry);
    assert!(entry.control().single());
    assert_eq!(entry.delimiters().deli_num(), 3);
    assert_eq!(entry.delimiters().cbw40_deli_num(), 3);
    assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + 4);
    installation.publish(Index::FIRST, TxPublication::default());
    let entry = WifiTxMetadataEntry::new(&installation.buffers.at[0].entry);
    assert!(!entry.control().single());
    assert_eq!(entry.delimiters().deli_num(), 0);
    assert_eq!(entry.delimiters().cbw40_deli_num(), 0);
}

#[test]
fn a_link_writes_the_next_descriptor_s_address_and_the_last_link_zero() {
    let mut installation = installation();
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
    let mut installation = installation();
    let psdu = installation.lay(Index::FIRST, TxMic::None, frame(2));
    let before = words(&installation);
    let entry = installation.buffers.at[0].entry;
    let mpdu = installation.mpdu(Index::FIRST, psdu);
    assert_eq!(mpdu.len(), MPDU, "what was laid, not the room");
    mpdu[1] |= 0x08;
    assert_eq!(installation.buffers.at[0].mpdu[1], 2 | 0x08);
    assert_eq!(installation.buffers.at[0].entry, entry);
    assert_eq!(words(&installation), before);
}

#[test]
fn a_buffer_s_bytes_are_its_entry_its_mpdu_and_its_tail_as_they_lie() {
    let mut installation = installation();
    let second = Index::<COUNT>::residue(1);
    let psdu = installation.lay(second, TxMic::Ccmp128, frame(3));
    let mpdu = installation.mpdu(second, psdu);
    assert_eq!(mpdu.len(), MPDU, "without the MIC's room");
    mpdu[0] = 9;
    let bytes = installation.bytes(second);
    assert_eq!(bytes.entry, &installation.buffers.at[1].entry);
    assert_eq!(bytes.mpdu[0], 9);
    assert_eq!(bytes.mpdu[1..MPDU], [3; MPDU - 1]);
    // The MIC's room after the MPDU is zeroed by the lay; the rest of the
    // room is the writer's.
    assert_eq!(bytes.mpdu[MPDU..MPDU + 8], [0; 8]);
    assert_eq!(bytes.mpdu[MPDU + 12..], [0xee; BYTES - MPDU - 12]);
    assert_eq!(bytes.tail, &[0; TX_TAIL_BYTES]);
    // Another buffer's bytes are its own: untouched.
    let first = installation.bytes(Index::FIRST);
    assert_eq!(first.mpdu, &[0; BYTES]);
    assert_eq!(first.entry, &[0; 8]);
}
