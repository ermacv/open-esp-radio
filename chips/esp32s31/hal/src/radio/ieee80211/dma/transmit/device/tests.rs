//! The transmit device over the journal: what each call writes, the air's
//! states and the stop.

extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_chips_family_radio_ieee80211_transmit_book::{
    AirNow, Device, Ended, Free, Linked, OnAir, Settled,
};
use oer_portable_bounded::{Index, Length};
use oer_portable_memory::Occupied;
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

use super::{
    TxAborted, TxBuffer, TxDevice, TxEnd, TxInstallation, TxPlace, TxPublication, TxQueueAir,
};
use crate::layouts::WifiTxMetadataEntry;
use crate::radio::ieee80211::dma::space::HostDma;
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::ieee80211::registers::tx::model::{MacTransmitQueues, QueueIs};
use crate::radio::ieee80211::registers::{
    MacInterface, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacPlacement, MacTxAbortCause, MacTxControlFrame, MacTxProgram, MacTxProtection,
};
use crate::radio::ieee80211::tx_queue::{Queue2, TxIdle, TxQueues, TxStopReset};
use crate::radio::phy::registers::journal::RadioMemories;
use crate::system::memory::dma_static::Placed;
use crate::types::MacTxQueueIndex;

type Queues = MacTransmitQueues<AsWritten>;
type Log = JournalLog<Queues>;
type OnJournal<'a> = crate::radio::phy::registers::journal::JournalPlacement<
    'a,
    Queues,
    oer_tools_test_journal::Unmarked,
>;

const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Two;
const COUNT: usize = 4;
const ROOM: usize = 64;
/// The longest MPDU: the room less the FCS.
const BYTES: usize = ROOM - 4;
const MPDU: usize = 24;
const ONE: Index<1> = Index::FIRST;

/// The chain value the book would give: a number the device carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Value(u16);

type Installation = TxInstallation<COUNT, ROOM>;
type Air = TxQueueAir<Queue2, Value>;
type Dev<'a, 'm, M> = TxDevice<'a, 'm, M, Queue2, Value, COUNT, ROOM>;

fn journal() -> (Log, RadioMemories) {
    let mut log = JournalLog::new(MacTransmitQueues::new(AsWritten));
    let memories = RadioMemories::new(&mut log, 0);
    (log, memories)
}

fn on_mac<R>(
    log: &Log,
    memories: RadioMemories,
    run: impl FnOnce(&mut WifiMacHal<'_, OnJournal<'_>>) -> R,
) -> R {
    with_mac(log, memories, |registers| {
        run(&mut WifiMacHal::from_mac(registers))
    })
    .expect("each memory holds its block's window")
}

struct Bench {
    installation: Occupied<'static, Installation>,
    air: Occupied<'static, Air>,
}

fn bench() -> Bench {
    let place: &'static ZeroedStatic<TxPlace<COUNT, ROOM>> =
        Box::leak(Box::new(ZeroedStatic::new()));
    let place = Placed::host(place.try_take().expect("the first take"));
    let into: &'static mut MaybeUninit<Installation> = Box::leak(Box::new(MaybeUninit::uninit()));
    let Ok(installation) = Installation::claim::<HostDma>(into, place) else {
        panic!("placed")
    };
    let into: &'static mut MaybeUninit<Air> = Box::leak(Box::new(MaybeUninit::uninit()));
    let TxQueues { two, .. } = TxQueues::opened();
    Bench {
        installation,
        air: Air::build(into, two),
    }
}

fn program() -> MacTxProgram {
    MacTxProgram::Legacy(
        MacLegacyTxProgram::new(MacLegacyTxParameters {
            control: MacTxControlFrame {
                protection: MacTxProtection::None,
                rate: MacLegacyRate::Ofdm6M,
                power_primary: 0x21,
                power_alternate: 0x22,
            },
            rate: MacLegacyRate::Ofdm6M,
            signal: 0x123,
            data_power: 0x33,
            timeout: 0x3ff,
            scheduler_priority: 0,
            packet_priority: 0,
            priority_count: 0,
            aifsn: 2,
            contention_window: 0,
            interface: MacInterface::Station,
            response: MacLegacyTxResponse::Ack,
            hardware_key_selector: 0,
        })
        .expect("a program"),
    )
}

fn device<'a, 'm, M: MacPlacement>(
    mac: &'a mut WifiMacHal<'m, M>,
    bench: &'a mut Bench,
    publication: TxPublication,
) -> Dev<'a, 'm, M> {
    TxDevice {
        mac,
        installation: &mut bench.installation,
        air: &mut bench.air,
        program: program(),
        publication,
    }
}

/// An MPDU of [`MPDU`] bytes, each `byte`.
fn frame(byte: u8) -> impl FnOnce(&mut [u8]) -> Length<BYTES> {
    move |bytes: &mut [u8]| {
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

fn reset() -> TxStopReset {
    TxStopReset { _private: () }
}

/// Every buffer laid, buffer `k` with bytes `k + 1`.
fn lay_every<M: MacPlacement>(mac: &mut WifiMacHal<'_, M>, bench: &mut Bench) {
    let mut device = device(mac, bench, TxPublication::default());
    for (at, byte) in Index::<COUNT>::every().into_iter().zip(1_u8..) {
        Device::<COUNT, BYTES, 1, Value>::lay(&mut device, at, frame(byte));
    }
}

/// The device's air: one of its three views.
type AirOf<'d, 'a, 'm, M> = AirNow<
    <Dev<'a, 'm, M> as Device<COUNT, BYTES, 1, Value>>::Free<'d>,
    <Dev<'a, 'm, M> as Device<COUNT, BYTES, 1, Value>>::OnAir<'d>,
    <Dev<'a, 'm, M> as Device<COUNT, BYTES, 1, Value>>::Ended<'d>,
>;

fn air<'d, 'a, 'm, M: MacPlacement>(device: &'d mut Dev<'a, 'm, M>) -> AirOf<'d, 'a, 'm, M> {
    Device::<COUNT, BYTES, 1, Value>::air(device, ONE)
}

use oer_portable_mmio::LayoutWord;

#[test]
fn the_claim_writes_each_buffer_word_once_and_a_lay_writes_its_entry_and_control_word() {
    let mut bench = bench();
    let stride = u32::try_from(size_of::<TxBuffer<ROOM>>()).unwrap();
    let claimed = words(&bench.installation);
    let first = claimed[0].1;
    for (at, (control, buffer, next)) in claimed.iter().enumerate() {
        assert_eq!((*control, *next), (0, 0));
        assert_eq!(*buffer, first + stride * u32::try_from(at).unwrap());
    }
    // The descriptors lie after the buffers in the place.
    assert_eq!(
        bench.installation.addresses[0].address().get(),
        first + stride * u32::try_from(COUNT).unwrap()
    );
    let (log, memories) = journal();
    on_mac(&log, memories, |mac| lay_every(mac, &mut bench));
    for (at, (control, buffer, next)) in words(&bench.installation).iter().enumerate() {
        let word = Index::<COUNT>::residue(at)
            .entry(bench.installation.descriptors)
            .word0();
        assert_eq!(*control, word.word());
        assert_eq!(usize::from(word.size()), 8 + ROOM, "the whole buffer");
        assert_eq!(usize::from(word.length()), 8 + MPDU + 4, "the transfer");
        assert!(word.tx_owned() && word.tx_last());
        assert_eq!(*buffer, claimed[at].1, "the buffer word is the claim's");
        assert_eq!(*next, 0, "no link before a send");
    }
    for (buffer, byte) in bench.installation.buffers.at.iter().zip(1_u8..) {
        let entry = WifiTxMetadataEntry::new(&buffer.entry);
        assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + 4);
        assert!(!entry.control().single());
        assert_eq!(&buffer.mpdu[..MPDU], &[byte; MPDU]);
        assert_eq!(&buffer.mpdu[MPDU..MPDU + 4], &[0; 4], "the FCS room");
    }
}

#[test]
fn an_aggregate_writes_its_entries_and_links_then_the_start_and_its_end_carries_the_value() {
    let mut bench = bench();
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        lay_every(mac, &mut bench);
        let laid = words(&bench.installation);
        let publication = TxPublication {
            single: false,
            delimiters: 3,
        };
        let mut device = device(mac, &mut bench, publication);
        let AirNow::Free(free) = air(&mut device) else {
            panic!("free")
        };
        let rest = Index::<COUNT>::every().into_iter().skip(1);
        let before = log.accesses().len();
        let linked = free.link_aggregate(Index::FIRST, rest);
        assert_eq!(
            log.accesses()[before..]
                .iter()
                .filter(|access| access.direction == Direction::Write)
                .count(),
            0,
            "a link writes memory, no register"
        );
        let before = log.accesses().len();
        let on_air = linked.start(Value(7));
        let writes = log.accesses()[before..]
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .count();
        assert_eq!(writes, 20, "the queue's start");
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        queues.take_on_air(QUEUE);
        let Err(on_air) = on_air.ended() else {
            panic!("no end yet")
        };
        queues.end(QUEUE);
        let Ok(ended) = on_air.ended() else {
            panic!("ended")
        };
        let Ok(Settled {
            chain, observation, ..
        }) = ended.settle()
        else {
            panic!("settled")
        };
        assert_eq!(chain, Value(7), "the value the start was given");
        assert!(matches!(observation, TxEnd::Completed(_)));
        let after = words(device.installation);
        for (at, ((control, buffer, next), (laid_control, laid_buffer, _))) in
            after.iter().zip(&laid).enumerate()
        {
            assert_eq!((control, buffer), (laid_control, laid_buffer));
            let expected = match at + 1 {
                COUNT => 0,
                following => device.installation.addresses[following].address().get(),
            };
            assert_eq!(*next, expected, "descriptor {at}");
        }
        for buffer in &device.installation.buffers.at {
            let entry = WifiTxMetadataEntry::new(&buffer.entry);
            assert_eq!(entry.delimiters().deli_num(), 3);
            assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + 4);
        }
        // A second chain in another order: the descriptor that linked to
        // the next one is the last now, its link zero again.
        let AirNow::Free(free) = air(&mut device) else {
            panic!("free")
        };
        let second = Index::<COUNT>::residue(1);
        let _on_air = free
            .link_aggregate(second, core::iter::once(Index::FIRST))
            .start(Value(8));
        let links = words(device.installation);
        assert_eq!(links[1].2, device.installation.addresses[0].address().get());
        assert_eq!(links[0].2, 0, "the chain's last link");
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        let AirNow::OnAir(on_air) = air(&mut device) else {
            panic!("on the air")
        };
        let Ok(ended) = on_air.ended() else {
            panic!("ended")
        };
        assert!(ended.settle().is_ok());
    });
    assert_eq!(queues.is(QUEUE), QueueIs::Idle);
}

#[test]
fn a_single_links_one_frame_and_a_rewrite_lends_its_mpdu_under_the_free_view() {
    let mut bench = bench();
    let (log, memories) = journal();
    on_mac(&log, memories, |mac| {
        lay_every(mac, &mut bench);
        let mut device = device(mac, &mut bench, TxPublication::default());
        let AirNow::Free(mut free) = air(&mut device) else {
            panic!("free")
        };
        let second = Index::<COUNT>::residue(1);
        free.rewrite(second, |mpdu| {
            assert_eq!(mpdu.len(), ROOM, "the MPDU's room, not the entry");
            mpdu[1] |= 0x08;
        });
        let _on_air = free.link_single(second).start(Value(1));
        assert_eq!(device.installation.buffers.at[1].mpdu[1], 2 | 0x08);
        assert_eq!(
            words(device.installation)[1].2,
            0,
            "a single's link is zero"
        );
    });
}

#[test]
fn a_stuck_detach_keeps_the_chain_ended_and_the_stop_lets_its_value_go() {
    let mut bench = bench();
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        lay_every(mac, &mut bench);
        let mut device = device(mac, &mut bench, TxPublication::default());
        let AirNow::Free(free) = air(&mut device) else {
            panic!("free")
        };
        let _on_air = free.link_single(Index::FIRST).start(Value(3));
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        queues.stick(QUEUE);
        let AirNow::OnAir(on_air) = air(&mut device) else {
            panic!("on the air")
        };
        let Ok(ended) = on_air.ended() else {
            panic!("ended")
        };
        assert!(ended.settle().is_err(), "the hardware held the chain");
        assert!(matches!(air(&mut device), AirNow::Ended(_)));
    });
    let Bench { air, .. } = bench;
    let (_place, idle, _stopped) = Air::stop(air, &reset());
    let TxIdle { .. } = idle;
}

#[test]
fn an_abort_that_found_valid_set_ends_the_chain_and_its_settlement_detaches_nothing() {
    let mut bench = bench();
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        lay_every(mac, &mut bench);
        let mut device = device(mac, &mut bench, TxPublication::default());
        let AirNow::Free(free) = air(&mut device) else {
            panic!("free")
        };
        let on_air = free.link_single(Index::FIRST).start(Value(5));
        let TxAborted::Ended(_ended) = on_air.abort(MacTxAbortCause::Forced, log.time()) else {
            panic!("the abort found VALID set")
        };
        // The abort wrote the whole next state: asked again, the air is
        // ended with the start's value.
        let AirNow::Ended(ended) = air(&mut device) else {
            panic!("ended")
        };
        let before = log.accesses().len();
        let Ok(Settled {
            chain, observation, ..
        }) = ended.settle()
        else {
            panic!("settled")
        };
        assert_eq!(log.accesses().len(), before, "no detach after an abort");
        assert_eq!((chain, observation), (Value(5), TxEnd::Aborted));
    });
    assert_eq!(queues.is(QUEUE), QueueIs::Idle);
}
