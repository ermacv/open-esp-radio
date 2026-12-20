extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, ArenaPlace, Brand, Handle, PlacedStatic};
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_tools_test_journal::{AsWritten, JournalLog, compare_runs};

use super::{
    TxAborted, TxCompletion, TxLaid, TxLayRefused, TxMpdu, TxNow, TxQueueDevice, TxTable,
    TxTableKey, TxTableRefused,
};
use crate::layouts::{DmaRef, DmaWindow};
use crate::radio::ieee80211::dma::space::{HOST_ARENA_BASE, HostDma};
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::ieee80211::registers::tx::model::{MacTransmitQueues, QueueIs};
use crate::radio::ieee80211::registers::{
    MacInterface, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacTxAbortCause, MacTxControlFrame, MacTxDetachStuck, MacTxProgram, MacTxProtection,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry, TxFrameRefused};
use crate::radio::ieee80211::tx_queue::{Queue1, Queue2, TxIdle, TxQueue, TxQueues, TxStopReset};
use crate::radio::phy::registers::journal::RadioMemories;
use crate::types::MacTxQueueIndex;

/// The MAC's queues over a journal: the model is the test's lever.
type Queues = MacTransmitQueues<AsWritten>;
type Log = JournalLog<Queues>;

/// A journal over the queues' model, and its memories.
fn journal() -> (Log, RadioMemories) {
    let mut log = JournalLog::new(MacTransmitQueues::new(AsWritten));
    let memories = RadioMemories::new(&mut log, 0);
    (log, memories)
}

/// The journal's MAC placement over the queues' model.
type OnJournal<'a> = crate::radio::phy::registers::journal::JournalPlacement<
    'a,
    Queues,
    oer_tools_test_journal::Unmarked,
>;

/// `run` over the MAC on `log`, lent as the HAL lends it.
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

const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Two;

/// A host placement at a model address.
pub(crate) struct HostPlace<T: 'static>(ZeroedStatic<T>);

/// The arena's model address, apart from the table's.
const ARENA_BASE: u32 = HOST_ARENA_BASE + 0x2_0000;

#[allow(unsafe_code, reason = "the tests' placement")]
// SAFETY: the value is the static's own, claimed once by `try_take`; the
// model address is followed by no hardware.
unsafe impl<T: crate::layouts::DmaLayout> PlacedStatic<T> for HostPlace<T> {
    fn claim(&'static self) -> Option<(&'static mut T, DmaRef<T>)> {
        Some((
            self.0.try_take()?,
            crate::system::memory::dma_address::model_reference(ARENA_BASE),
        ))
    }
}

macro_rules! host_place {
    (static $name:ident: $ty:ty = zeroed in $section:literal;) => {
        static $name: HostPlace<$ty> = HostPlace(ZeroedStatic::new());
    };
}

const SIZE: usize = 64;
const COUNT: usize = 4;
const BYTES: usize = COUNT * SIZE;
const DESCRIPTORS: usize = 3;

/// One test a brand and a table's key, each with its place: a place is
/// claimed once.
macro_rules! brand {
    ($name:ident) => {
        #[allow(unsafe_code, reason = "this crate's own expansion of `arena!`")]
        mod $name {
            use super::{HostPlace, ZeroedStatic};
            oer_portable_memory::arena! {
                pub(crate) Tx: window crate::layouts::DmaWindow, count 4, size 64, floor 0,
                    placed by host_place as HostPlace in ".dma.bss.transmit_test";
            }

            /// The test's table.
            pub(crate) enum Key {}

            static TABLE: ZeroedStatic<super::super::TxDescriptors<3>> = ZeroedStatic::new();

            // SAFETY: `TABLE` is this module's, which no other key names,
            // and `try_take` gives its value once.
            unsafe impl super::TxTableKey<3> for Key {
                fn claim()
                -> Option<crate::system::memory::dma_static::Placed<super::super::TxDescriptors<3>>>
                {
                    TABLE
                        .try_take()
                        .map(crate::system::memory::dma_static::Placed::host)
                }
            }
        }
    };
}

type Device<Q, K, B> = TxQueueDevice<Q, K, B, u16, SIZE, DESCRIPTORS>;

/// A device of queue `Q` over its own key and its arena, built, with every
/// handle of its arena.
struct Bench<Q: TxQueue + 'static, K: 'static, B: Brand + 'static> {
    device: Occupied<'static, Device<Q, K, B>>,
    arena: Arena<B, BYTES>,
    handles: Vec<Handle<B>>,
}

fn bench<Q, K, B>(queue: TxIdle<Q>) -> Bench<Q, K, B>
where
    Q: TxQueue + 'static,
    K: TxTableKey<DESCRIPTORS>,
    B: Brand<Window = DmaWindow, Static = HostPlace<ArenaPlace<B, BYTES>>>,
{
    let (arena, fresh) = Arena::<B, BYTES>::claim().unwrap();
    let table = TxTable::<K, DESCRIPTORS>::claim::<HostDma>().ok().unwrap();
    let place: &'static mut MaybeUninit<Device<Q, K, B>> =
        Box::leak(Box::new(MaybeUninit::uninit()));
    Bench {
        device: TxQueueDevice::build(place, table, queue),
        arena,
        handles: fresh.collect(),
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
        .unwrap(),
    )
}

/// An MPDU of `length` bytes written at `at` in `handle`'s bytes, each
/// byte `fill`.
fn write_mpdu<B: Brand<Window = DmaWindow>>(
    arena: &Arena<B, BYTES>,
    handle: &mut Handle<B>,
    at: usize,
    length: usize,
    fill: u8,
) -> TxMpdu {
    arena.bytes_mut(handle)[at..at + length].fill(fill);
    TxMpdu {
        at,
        length,
        hardware_mic_length: 0,
    }
}

/// The frame of `length` bytes of `fill` at `at`, laid out in `handle`.
fn laid<B: Brand<Window = DmaWindow>>(
    arena: &Arena<B, BYTES>,
    mut handle: Handle<B>,
    at: usize,
    length: usize,
    fill: u8,
) -> TxLaid<B, SIZE> {
    let mpdu = write_mpdu(arena, &mut handle, at, length, fill);
    match TxLaid::lay(arena, handle, mpdu, TxEntry::default(), TxCapacity::Minimal) {
        Ok(laid) => laid,
        Err((refused, _)) => panic!("{refused:?}"),
    }
}

/// The byte at `at` of each handle given back, its tag and its span.
fn fills<B: Brand<Window = DmaWindow>>(
    arena: &Arena<B, BYTES>,
    back: &[(Handle<B>, u16)],
    at: usize,
) -> Vec<(u8, u16, usize)> {
    back.iter()
        .map(|(handle, tag)| (arena.bytes(handle)[at], *tag, handle.span().len()))
        .collect()
}

fn stop_reset() -> TxStopReset {
    TxStopReset { _private: () }
}

/// Queue 2's idle right of an opening, the three others retired with their
/// parts of the reset.
fn queue_two() -> TxIdle<Queue2> {
    let TxQueues {
        zero,
        one,
        two,
        three,
        ..
    } = TxQueues::opened();
    let resets = stop_reset().split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.three.retire(three);
    two
}

/// The descriptors' buffer and next words, by descriptor.
fn words<Q: TxQueue, K, B: Brand>(device: &Device<Q, K, B>) -> Vec<(u32, u32)> {
    device
        .table
        .descriptors
        .chain
        .iter()
        .map(|descriptor| (descriptor.buffer_address(), descriptor.next_address()))
        .collect()
}

fn link<Q: TxQueue, K, B: Brand>(device: &Device<Q, K, B>, at: usize) -> u32 {
    device.table.links[at].address().get()
}

/// What a stop gave back, the table and the empty place.
type Stopped<K, B> = (
    Vec<(Handle<B>, u16)>,
    TxTable<K, DESCRIPTORS>,
    &'static mut MaybeUninit<Device<Queue2, K, B>>,
);

/// The device's stop with queue 2's part of the reset.
fn stopped<K, B>(
    device: Occupied<'static, Device<Queue2, K, B>>,
    arena: &Arena<B, BYTES>,
) -> Stopped<K, B>
where
    K: TxTableKey<DESCRIPTORS>,
    B: Brand<Window = DmaWindow>,
{
    let mut back = Vec::new();
    let (table, place) =
        TxQueueDevice::stop(device, arena, stop_reset().split().two, |handle, tag| {
            back.push((handle, tag));
        });
    (back, table, place)
}

#[test]
fn a_key_s_table_is_claimed_once() {
    brand!(once);
    let Ok(_table) = TxTable::<once::Key, DESCRIPTORS>::claim::<HostDma>() else {
        panic!("the first claim")
    };
    assert_eq!(
        TxTable::<once::Key, DESCRIPTORS>::claim::<HostDma>().err(),
        Some(TxTableRefused::Claimed),
        "a second claim of the key is refused"
    );
}

#[test]
fn a_send_lends_its_frames_in_order_each_from_its_entry_the_last_link_zero() {
    brand!(lends);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, lends::Key, lends::Tx>(queue_two());
    // Each MPDU at its own offset: each buffer is lent from its entry, the
    // MPDU's start less eight.
    let first = laid(&arena, handles.remove(0), 20, 10, 0x11);
    let second = laid(&arena, handles.remove(0), 12, 4, 0x22);
    let third = laid(&arena, handles.remove(0), 8, 6, 0x33);
    let head = device.table.links[0];
    let mut frames = Some((first, [(second, 2), (third, 3)]));
    let difference = compare_runs(
        || MacTransmitQueues::new(AsWritten),
        |log| {
            let memories = RadioMemories::new(log, 0);
            let (first, rest) = frames.take().expect("one send");
            on_mac(log, memories, |mac| {
                let TxNow::Free(free) = device.now() else {
                    panic!("a built device's queue is free");
                };
                let (_on_air, mut rest) =
                    free.send(mac, &arena, (first, 1), rest.into_iter(), program());
                assert!(rest.next().is_none(), "the table took all three");
            });
        },
        |log| {
            let memories = RadioMemories::new(log, 0);
            on_mac(log, memories, |mac| {
                mac.registers().start_chain_mac_tx(QUEUE, head, program());
            });
        },
    );
    // The device asks the queue for nothing but its start on the head.
    assert_eq!(difference, None);
    assert_eq!(
        words(&device),
        [
            (ARENA_BASE + 12, link(&device, 1)),
            (ARENA_BASE + SIZE as u32 + 4, link(&device, 2)),
            (ARENA_BASE + 2 * SIZE as u32, 0),
        ]
    );
    let (back, _table, _place) = stopped(device, &arena);
    // Back in the chain's order, each with its tag, its span and its bytes.
    assert_eq!(
        back.iter()
            .map(|(handle, tag)| (*tag, handle.span().len()))
            .collect::<Vec<_>>(),
        [(1, SIZE), (2, SIZE), (3, SIZE)]
    );
    assert_eq!(&arena.bytes(&back[0].0)[20..30], &[0x11; 10]);
    assert_eq!(&arena.bytes(&back[1].0)[12..16], &[0x22; 4]);
    assert_eq!(&arena.bytes(&back[2].0)[8..14], &[0x33; 6]);
}

#[test]
fn frames_beyond_the_table_stay_the_caller_s() {
    brand!(beyond);
    let Bench {
        mut device,
        arena,
        handles,
    } = bench::<Queue2, beyond::Key, beyond::Tx>(queue_two());
    let mut frames = handles
        .into_iter()
        .zip(1_u8..)
        .map(|(handle, fill)| (laid(&arena, handle, 8, 10, fill), u16::from(fill)));
    let first = frames.next().expect("four handles");
    let (log, memories) = journal();
    let left = on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (_on_air, rest) = free.send(mac, &arena, first, frames, program());
        rest.map(|(laid, tag)| (laid.into_handle(), tag))
            .collect::<Vec<_>>()
    });
    // Three descriptors: the fourth frame is the caller's, laid out.
    assert_eq!(fills(&arena, &left, 8), [(4, 4, SIZE)]);
    let (back, _table, _place) = stopped(device, &arena);
    assert_eq!(
        fills(&arena, &back, 8),
        [(1, 1, SIZE), (2, 2, SIZE), (3, 3, SIZE)]
    );
}

#[test]
fn a_frame_without_its_entry_room_or_too_long_gives_the_handle_back_unwritten() {
    brand!(refused);
    let Bench {
        arena, mut handles, ..
    } = bench::<Queue2, refused::Key, refused::Tx>(queue_two());
    let mut short = handles.remove(0);
    let mpdu = write_mpdu(&arena, &mut short, 4, 4, 0x44);
    let before = arena.bytes(&short).to_vec();
    let Err((refusal, short)) =
        TxLaid::<_, SIZE>::lay(&arena, short, mpdu, TxEntry::default(), TxCapacity::Minimal)
    else {
        panic!("no entry room")
    };
    assert_eq!(refusal, TxLayRefused::NoEntryRoom);
    assert_eq!(arena.bytes(&short), before);
    // The entry, 53 bytes and the FCS are one more than the buffer.
    let mut long = short;
    let mpdu = write_mpdu(&arena, &mut long, 8, 53, 0x55);
    let before = arena.bytes(&long).to_vec();
    let Err((refusal, long)) =
        TxLaid::<_, SIZE>::lay(&arena, long, mpdu, TxEntry::default(), TxCapacity::Minimal)
    else {
        panic!("too long")
    };
    assert_eq!(refusal, TxLayRefused::Frame(TxFrameRefused::BufferTooSmall));
    assert_eq!(arena.bytes(&long), before);
}

#[test]
fn a_chain_ends_and_its_detach_gives_every_frame_back_for_another_send() {
    brand!(detached);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, detached::Key, detached::Tx>(queue_two());
    let first = laid(&arena, handles.remove(0), 8, 10, 0x5a);
    let second = laid(&arena, handles.remove(0), 8, 10, 0x6b);
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (on_air, _) = free.send(
            mac,
            &arena,
            (first, 7),
            [(second, 8)].into_iter(),
            program(),
        );
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        queues.take_on_air(QUEUE);
        // No end while the chain is on the air: the view back.
        let Err(_on_air) = on_air.ended(mac) else {
            panic!("no end on the air");
        };
        let TxNow::OnAir(on_air) = device.now() else {
            panic!("asked again: on the air");
        };
        queues.end(QUEUE);
        let Ok((_ended, observation)) = on_air.ended(mac) else {
            panic!("the end is reported");
        };
        // Asked again, the device answers the same completion.
        let TxNow::Ended(ended, TxCompletion::Frame(again)) = device.now() else {
            panic!("asked again: ended");
        };
        assert_eq!(again, observation);
        let Ok(_free) = ended.settle(mac, &arena, |handle, tag| back.push((handle, tag))) else {
            panic!("the detach releases the chain");
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Idle);
        assert_eq!(fills(&arena, &back, 8), [(0x5a, 7, SIZE), (0x6b, 8, SIZE)]);
        // The queue free again: the same buffer is laid out and sent again
        // from the first descriptor, a chain of one, its link zero.
        let (handle, _) = back.remove(0);
        let again = laid(&arena, handle, 8, 10, 0x7c);
        let TxNow::Free(free) = device.now() else {
            panic!("free again");
        };
        let (_on_air, _) = free.send(mac, &arena, (again, 9), core::iter::empty(), program());
    });
    assert_eq!(queues.publications(QUEUE), 2);
    assert_eq!(words(&device)[0], (ARENA_BASE, 0));
    let (rest, _table, _place) = stopped(device, &arena);
    assert_eq!(fills(&arena, &rest, 8), [(0x7c, 9, SIZE)]);
}

#[test]
fn a_chain_with_a_block_ack_ends_by_its_completion() {
    brand!(block_ack);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, block_ack::Key, block_ack::Tx>(queue_two());
    let first = laid(&arena, handles.remove(0), 8, 10, 0x5a);
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (on_air, _) = free.send(mac, &arena, (first, 1), core::iter::empty(), program());
        queues.take_on_air(QUEUE);
        let Err(on_air) = on_air.ended_with_block_ack(mac) else {
            panic!("no end on the air");
        };
        queues.end(QUEUE);
        let Ok((_ended, observation)) = on_air.ended_with_block_ack(mac) else {
            panic!("the end is reported");
        };
        let TxNow::Ended(_, TxCompletion::BlockAck(again)) = device.now() else {
            panic!("ended with its BlockAck");
        };
        assert_eq!(again, observation);
    });
}

#[test]
fn a_device_of_another_queue_sends_on_that_queue() {
    brand!(anyqueue);
    let TxQueues { one, .. } = TxQueues::opened();
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue1, anyqueue::Key, anyqueue::Tx>(one);
    let first = laid(&arena, handles.remove(0), 8, 10, 0x5a);
    let (log, memories) = journal();
    let answers = log.answers();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (on_air, _) = free.send(mac, &arena, (first, 1), core::iter::empty(), program());
        assert_eq!(answers.is(MacTxQueueIndex::One), QueueIs::Published);
        assert_eq!(answers.is(QUEUE), QueueIs::Idle);
        answers.take_on_air(MacTxQueueIndex::One);
        answers.end(MacTxQueueIndex::One);
        let Ok((ended, _)) = on_air.ended(mac) else {
            panic!("ended");
        };
        let Ok(_free) = ended.settle(mac, &arena, |_, _| ()) else {
            panic!("detached");
        };
    });
    assert_eq!(answers.is(MacTxQueueIndex::One), QueueIs::Idle);
}

#[test]
fn a_stuck_detach_gives_nothing_and_detaches_again_until_the_stop() {
    brand!(stuck);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, stuck::Key, stuck::Tx>(queue_two());
    let first = laid(&arena, handles.remove(0), 8, 10, 0x33);
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (on_air, _) = free.send(mac, &arena, (first, 3), core::iter::empty(), program());
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        queues.stick(QUEUE);
        let Ok((ended, _)) = on_air.ended(mac) else {
            panic!("ended");
        };
        let Err(MacTxDetachStuck) = ended.settle(mac, &arena, |_, _| panic!("nothing back")) else {
            panic!("stuck");
        };
        // The queue stays ended: a later settle detaches again, and is
        // stuck again.
        let TxNow::Ended(ended, _) = device.now() else {
            panic!("still ended");
        };
        let Err(MacTxDetachStuck) = ended.settle(mac, &arena, |_, _| panic!("nothing back")) else {
            panic!("stuck again");
        };
    });
    // The stop's reset gives the chain back; a device is built again on
    // the table, the queue free.
    let (back, table, place) = stopped(device, &arena);
    assert_eq!(fills(&arena, &back, 8), [(0x33, 3, SIZE)]);
    let mut device = TxQueueDevice::build(place, table, queue_two());
    assert!(matches!(device.now(), TxNow::Free(_)));
    let (none, _table, _place) = stopped(device, &arena);
    assert!(none.is_empty(), "a free queue's stop gives nothing");
}

#[test]
fn an_abort_gives_the_chain_back_only_when_it_found_the_queue_valid() {
    brand!(aborted);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, aborted::Key, aborted::Tx>(queue_two());
    let first = laid(&arena, handles.remove(0), 8, 10, 0x11);
    let again = laid(&arena, handles.remove(0), 8, 10, 0x22);
    let (log, memories) = journal();
    let queues = log.answers();
    // The run's time: each sample a microsecond on, so the abort's settle
    // ends.
    let counter = log.time();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (on_air, _) = free.send(mac, &arena, (first, 1), core::iter::empty(), program());
        // A timeout-edge abort without its edge writes nothing.
        let TxAborted::NoEdge(on_air) = on_air.abort(
            mac,
            &arena,
            MacTxAbortCause::TimeoutEdge,
            &counter,
            |_, _| panic!("nothing back without an edge"),
        ) else {
            panic!("no edge");
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        // Published and not yet on the air: VALID set, the abort releases.
        let TxAborted::Released(free) = on_air.abort(
            mac,
            &arena,
            MacTxAbortCause::Forced,
            &counter,
            |handle, tag| back.push((handle, tag)),
        ) else {
            panic!("released");
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Idle);
        // On the air: VALID clear, the abort gives nothing.
        let (on_air, _) = free.send(mac, &arena, (again, 2), core::iter::empty(), program());
        queues.take_on_air(QUEUE);
        let TxAborted::OnAir(_) =
            on_air.abort(mac, &arena, MacTxAbortCause::Forced, &counter, |_, _| {
                panic!("nothing back on the air")
            })
        else {
            panic!("on the air");
        };
        assert_eq!(queues.is(QUEUE), QueueIs::OnAir);
    });
    assert!(matches!(device.now(), TxNow::OnAir(_)));
    assert_eq!(fills(&arena, &back, 8), [(0x11, 1, SIZE)]);
    let (rest, _table, _place) = stopped(device, &arena);
    assert_eq!(fills(&arena, &rest, 8), [(0x22, 2, SIZE)]);
}

#[test]
fn the_stop_with_a_chain_on_the_air_gives_it_back_by_the_reset() {
    brand!(stop_on_air);
    let Bench {
        mut device,
        arena,
        mut handles,
    } = bench::<Queue2, stop_on_air::Key, stop_on_air::Tx>(queue_two());
    let first = laid(&arena, handles.remove(0), 8, 10, 0x44);
    let second = laid(&arena, handles.remove(0), 8, 10, 0x55);
    let (log, memories) = journal();
    let queues = log.answers();
    on_mac(&log, memories, |mac| {
        let TxNow::Free(free) = device.now() else {
            panic!("free");
        };
        let (_on_air, _rest) = free.send(
            mac,
            &arena,
            (first, 4),
            [(second, 5)].into_iter(),
            program(),
        );
        queues.take_on_air(QUEUE);
    });
    let (back, _table, _place) = stopped(device, &arena);
    assert_eq!(fills(&arena, &back, 8), [(0x44, 4, SIZE), (0x55, 5, SIZE)]);
}
