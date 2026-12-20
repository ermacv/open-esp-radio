extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, ArenaPlace, Brand, Handle, PlacedStatic};
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_tools_test_journal::{AsWritten, JournalLog, compare_runs};

use super::{
    TxAborted, TxChain, TxChainIdle, TxChainKey, TxDetachStuck, TxEnded, TxHeld, TxHoldRefused,
    TxMpdu, TxTable, TxTableRefused,
};
use crate::layouts::{DmaRef, DmaWindow};
use crate::radio::ieee80211::dma::space::{HOST_ARENA_BASE, HostDma};
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::ieee80211::registers::tx::model::{MacTransmitQueues, QueueIs};
use crate::radio::ieee80211::registers::{
    MacInterface, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacPlacement, MacTxAbortCause, MacTxControlFrame, MacTxDetachStuck, MacTxProgram,
    MacTxProtection,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry, TxFrameRefused};
use crate::radio::ieee80211::tx_queue::{
    Queue1, Queue2, TxBusy, TxIdle, TxQueue, TxQueues, TxStopReset,
};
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
const SEATS: usize = 3;

/// One test a brand and a chain's key, each with its place: a place is
/// claimed once.
macro_rules! brand {
    ($name:ident) => {
        brand!($name, seats 3);
    };
    ($name:ident, seats $seats:literal) => {
        #[allow(unsafe_code, reason = "this crate's own expansion of `arena!`")]
        mod $name {
            use super::{HostPlace, ZeroedStatic};
            oer_portable_memory::arena! {
                pub(crate) Tx: window crate::layouts::DmaWindow, count 4, size 64, floor 0,
                    placed by host_place as HostPlace in ".dma.bss.transmit_test";
            }

            /// The test's chain.
            pub(crate) enum Key {}

            static TABLE: ZeroedStatic<super::super::TxDescriptors<$seats>> =
                ZeroedStatic::new();

            // SAFETY: `TABLE` is this module's, which no other key names,
            // and `try_take` gives its value once.
            unsafe impl super::TxChainKey<$seats> for Key {
                fn claim() -> Option<
                    crate::system::memory::dma_static::Placed<super::super::TxDescriptors<$seats>>,
                > {
                    TABLE
                        .try_take()
                        .map(crate::system::memory::dma_static::Placed::host)
                }
            }
        }
    };
}

type Chain<K, B> = TxChain<K, B, SIZE, SEATS>;
type Held<K> = TxHeld<K, SEATS>;

/// The chain over its own key and its arena, built, with every handle of
/// its arena, the chain's idle and the four rights of an opening.
struct Bench<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow> + 'static> {
    chain: Occupied<'static, Chain<K, B>>,
    arena: Arena<B, BYTES>,
    handles: Vec<Handle<B>>,
    idle: TxChainIdle<K>,
    queues: TxQueues,
}

fn bench<K, B>() -> Bench<K, B>
where
    K: TxChainKey<SEATS>,
    B: Brand<Window = DmaWindow, Static = HostPlace<ArenaPlace<B, BYTES>>>,
{
    let (arena, fresh) = Arena::<B, BYTES>::claim().unwrap();
    let (table, idle) = TxTable::<K, SEATS>::claim::<HostDma>().ok().unwrap();
    let place: &'static mut MaybeUninit<Chain<K, B>> = Box::leak(Box::new(MaybeUninit::uninit()));
    Bench {
        chain: TxChain::build(place, table),
        arena,
        handles: fresh.collect(),
        idle,
        queues: TxQueues::opened(),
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

fn hold<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>>(
    chain: &mut Chain<K, B>,
    arena: &Arena<B, BYTES>,
    mut handle: Handle<B>,
    at: usize,
    length: usize,
    fill: u8,
) -> Held<K> {
    let mpdu = write_mpdu(arena, &mut handle, at, length, fill);
    match chain.hold(arena, handle, mpdu, TxEntry::default(), TxCapacity::Minimal) {
        Ok(seat) => seat,
        Err((refused, _)) => panic!("{refused:?}"),
    }
}

fn stop_reset() -> TxStopReset {
    TxStopReset { _private: () }
}

/// The descriptors' buffer and next words, by seat.
fn words<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>>(
    chain: &Chain<K, B>,
) -> Vec<(u32, u32)> {
    chain
        .table
        .descriptors
        .chain
        .iter()
        .map(|descriptor| (descriptor.buffer_address(), descriptor.next_address()))
        .collect()
}

fn link<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>>(
    chain: &Chain<K, B>,
    seat: usize,
) -> u32 {
    chain.table.links[seat].address().get()
}

/// The journal's accesses of `start` from `first`, against the queue's
/// start on the chain at `head` with the same program: the chain asks the
/// queue for nothing else.
fn started<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>>(
    chain: &mut Chain<K, B>,
    arena: &Arena<B, BYTES>,
    queue: TxIdle<Queue2>,
    idle: TxChainIdle<K>,
    first: &Held<K>,
    head: DmaRef<crate::layouts::WifiTxDmaDescriptor>,
) -> TxBusy<Queue2, K> {
    let mut busy = None;
    let mut rights = Some((queue, idle));
    let difference = compare_runs(
        || MacTransmitQueues::new(AsWritten),
        |log| {
            let memories = RadioMemories::new(log, 0);
            let (queue, idle) = rights.take().expect("one start");
            busy = Some(on_mac(log, memories, |mac| {
                chain.start(mac, arena, queue, idle, first, program())
            }));
        },
        |log| {
            let memories = RadioMemories::new(log, 0);
            on_mac(log, memories, |mac| {
                mac.registers().start_chain_mac_tx(QUEUE, head, program());
            });
        },
    );
    assert_eq!(difference, None);
    busy.expect("started")
}

/// The chain's start on `mac`.
fn start<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>, M: MacPlacement>(
    chain: &mut Chain<K, B>,
    mac: &mut WifiMacHal<'_, M>,
    arena: &Arena<B, BYTES>,
    queue: TxIdle<Queue2>,
    idle: TxChainIdle<K>,
    first: &Held<K>,
) -> TxBusy<Queue2, K> {
    chain.start(mac, arena, queue, idle, first, program())
}

/// The three other queues' rights retired with their parts of the reset.
fn retire_others(queues: TxQueues) -> TxIdle<Queue2> {
    let TxQueues {
        zero,
        one,
        two,
        three,
        ..
    } = queues;
    let resets = stop_reset().split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.three.retire(three);
    two
}

fn head<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>>(
    chain: &Chain<K, B>,
    seat: usize,
) -> DmaRef<crate::layouts::WifiTxDmaDescriptor> {
    chain.table.links[seat]
}

/// A detach's end, the chain let go.
fn let_go<Q: TxQueue, K>(detached: Result<TxEnded<Q, K>, TxDetachStuck<Q, K>>) -> TxEnded<Q, K> {
    match detached {
        Ok(ended) => ended,
        Err(TxDetachStuck { fault, .. }) => panic!("{fault:?}"),
    }
}

/// The chain reclaimed after the stop's reset: the queue's idle right
/// given back to its part, the chain's idle kept.
fn reclaimed<K: TxChainKey<SEATS>, B: Brand<Window = DmaWindow>, Q: TxQueue>(
    chain: &mut Chain<K, B>,
    arena: &Arena<B, BYTES>,
    busy: TxBusy<Q, K>,
) -> TxChainIdle<K> {
    let reset = stop_reset();
    let (queue, idle): TxEnded<Q, K> = chain.reclaim(arena, &reset, busy);
    let TxIdle { .. } = queue;
    let _parts = reset.split();
    idle
}

#[test]
fn a_key_s_table_and_its_chain_s_idle_are_claimed_once() {
    brand!(once);
    let Ok((_table, TxChainIdle { .. })) = TxTable::<once::Key, SEATS>::claim::<HostDma>() else {
        panic!("the first claim")
    };
    assert_eq!(
        TxTable::<once::Key, SEATS>::claim::<HostDma>().err(),
        Some(TxTableRefused::Claimed),
        "a second claim of the key is refused"
    );
}

#[test]
fn a_start_lends_its_first_frame_and_those_held_after_it_in_seat_order() {
    brand!(lends);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<lends::Key, lends::Tx>();
    let queue = retire_others(queues);
    // Three seats hold frames; seat 1 is given back: the chain is seats 0
    // and 2, linked past the empty one.
    let first = handles.remove(0);
    let second = handles.remove(0);
    let third = handles.remove(0);
    let first = hold(&mut chain, &arena, first, 20, 10, 0x11);
    let given = hold(&mut chain, &arena, second, 12, 4, 0x22);
    let last = hold(&mut chain, &arena, third, 8, 6, 0x33);
    assert_eq!((first.seat().get(), last.seat().get()), (0, 2));
    let _second = chain.give_back(&idle, given).ok().expect("held");
    let head = head(&chain, 0);
    let busy = started(&mut chain, &arena, queue, idle, &first, head);
    // Each buffer is lent from its entry: the MPDU's start less eight.
    assert_eq!(
        words(&chain),
        [
            (ARENA_BASE + 12, link(&chain, 2)),
            (0, 0),
            (ARENA_BASE + 2 * SIZE as u32, 0),
        ]
    );
    let idle = reclaimed(&mut chain, &arena, busy);
    // Held again after the reset: each frame comes back with the chain's
    // idle.
    let first = chain.give_back(&idle, first).ok().expect("held again");
    assert_eq!(&arena.bytes(&first)[20..30], &[0x11; 10]);
    assert!(chain.give_back(&idle, last).is_ok());
}

#[test]
fn a_start_from_a_later_frame_leaves_the_frames_before_it_held() {
    brand!(later);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<later::Key, later::Tx>();
    let queue = retire_others(queues);
    let first = handles.remove(0);
    let second = handles.remove(0);
    let first = hold(&mut chain, &arena, first, 8, 4, 0x11);
    let second = hold(&mut chain, &arena, second, 8, 4, 0x22);
    let head = head(&chain, 1);
    let busy = started(&mut chain, &arena, queue, idle, &second, head);
    // The first frame's descriptor is not written; the second's is.
    assert_eq!(words(&chain)[0], (0, 0));
    assert_eq!(words(&chain)[1], (ARENA_BASE + SIZE as u32, 0));
    let idle = reclaimed(&mut chain, &arena, busy);
    // The first frame was never lent: its bytes are as written.
    let handle = chain.give_back(&idle, first).ok().expect("held");
    assert_eq!(&arena.bytes(&handle)[8..12], &[0x11; 4]);
    assert!(chain.give_back(&idle, second).is_ok());
}

#[test]
fn a_hold_goes_after_the_last_frame_so_the_seats_order_is_the_holds_order() {
    brand!(order);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<order::Key, order::Tx>();
    let queue = retire_others(queues);
    let first = handles.remove(0);
    let second = handles.remove(0);
    let third = handles.remove(0);
    let fourth = handles.remove(0);
    let first = hold(&mut chain, &arena, first, 8, 4, 0x11);
    let middle = hold(&mut chain, &arena, second, 8, 4, 0x22);
    // The first two are held; the second is given back, and the next hold
    // goes after the first, into the seat the second left: no frame is
    // held after it.
    let _second = chain.give_back(&idle, middle).ok().expect("held");
    let third = hold(&mut chain, &arena, third, 8, 4, 0x33);
    assert_eq!(third.seat().get(), 1);
    // A hole in the middle is passed over and not filled: the next hold
    // goes after the last frame held.
    let spare = chain.give_back(&idle, first).ok().expect("held");
    let fourth = hold(&mut chain, &arena, fourth, 8, 4, 0x44);
    assert_eq!(fourth.seat().get(), 2);
    // Seat 2 is the last: the hole in front of it takes nothing.
    match chain.hold(
        &arena,
        spare,
        TxMpdu {
            at: 8,
            length: 4,
            hardware_mic_length: 0,
        },
        TxEntry::default(),
        TxCapacity::Minimal,
    ) {
        Err((TxHoldRefused::Full, _spare)) => {}
        _ => panic!("the hole before the last frame is not filled"),
    }
    // On the air: the frame held at seat 1, then the one at seat 2.
    let head = head(&chain, 1);
    let busy = started(&mut chain, &arena, queue, idle, &third, head);
    assert_eq!(words(&chain)[1].1, link(&chain, 2));
    let TxChainIdle { .. } = reclaimed(&mut chain, &arena, busy);
}

#[test]
fn a_full_chain_or_a_frame_without_its_entry_room_gives_the_handle_back_unwritten() {
    brand!(refused);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<refused::Key, refused::Tx>();
    let _queue = retire_others(queues);
    let mut short = handles.remove(0);
    let mpdu = write_mpdu(&arena, &mut short, 4, 4, 0x44);
    let before = arena.bytes(&short).to_vec();
    let (refusal, short) = chain
        .hold(&arena, short, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(refusal, TxHoldRefused::NoEntryRoom);
    assert_eq!(arena.bytes(&short), before);
    // The entry, 53 bytes and the FCS are one more than the buffer.
    let mut long = short;
    let mpdu = write_mpdu(&arena, &mut long, 8, 53, 0x55);
    let before = arena.bytes(&long).to_vec();
    let (refusal, long) = chain
        .hold(&arena, long, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(
        refusal,
        TxHoldRefused::Frame(TxFrameRefused::BufferTooSmall)
    );
    assert_eq!(arena.bytes(&long), before);
    for _ in 0..SEATS {
        let handle = handles.remove(0);
        let _ = hold(&mut chain, &arena, handle, 8, 4, 0x66);
    }
    let mut last = long;
    let mpdu = write_mpdu(&arena, &mut last, 8, 4, 0x77);
    let (refusal, _) = chain
        .hold(&arena, last, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(refusal, TxHoldRefused::Full);
    let TxChainIdle { .. } = idle;
}

#[test]
fn the_detach_after_a_completion_holds_every_frame_again_for_another_start() {
    brand!(detached);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<detached::Key, detached::Tx>();
    let queue = retire_others(queues);
    let handle = handles.remove(0);
    let held = hold(&mut chain, &arena, handle, 8, 10, 0x5a);
    let (log, memories) = journal();
    let queues = log.answers();
    let (queue, idle) = on_mac(&log, memories, |mac| {
        let busy = start(&mut chain, mac, &arena, queue, idle, &held);
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        queues.take_on_air(QUEUE);
        // No completion while the chain is on the air.
        assert!(chain.completion(mac, &busy).is_none());
        queues.end(QUEUE);
        let (_, completed) = chain.completion(mac, &busy).expect("ended");
        let (queue, idle) = let_go(chain.detach(mac, &arena, busy, completed));
        assert_eq!(queues.is(QUEUE), QueueIs::Idle);
        // Held again: a second start lends the same frame from the same
        // entry.
        let busy = start(&mut chain, mac, &arena, queue, idle, &held);
        assert_eq!(words(&chain)[0].0, ARENA_BASE);
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        let (_, completed) = chain.completion(mac, &busy).expect("ended");
        let_go(chain.detach(mac, &arena, busy, completed))
    });
    assert_eq!(queues.publications(QUEUE), 2);
    // Given back, the handle is the one held: its span and its bytes.
    let handle = chain.give_back(&idle, held).ok().expect("held");
    assert_eq!(handle.span().len(), SIZE);
    assert_eq!(&arena.bytes(&handle)[8..18], &[0x5a; 10]);
    let TxIdle { .. } = queue;
}

#[test]
fn a_chain_goes_on_any_queue_and_its_ends_name_that_queue() {
    brand!(anyqueue);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<anyqueue::Key, anyqueue::Tx>();
    let TxQueues { one, .. } = queues;
    let handle = handles.remove(0);
    let held = hold(&mut chain, &arena, handle, 8, 10, 0x5a);
    let (log, memories) = journal();
    let answers = log.answers();
    let (one, idle) = on_mac(&log, memories, |mac| {
        let busy: TxBusy<Queue1, anyqueue::Key> =
            chain.start(mac, &arena, one, idle, &held, program());
        assert_eq!(answers.is(MacTxQueueIndex::One), QueueIs::Published);
        assert_eq!(answers.is(QUEUE), QueueIs::Idle);
        answers.take_on_air(MacTxQueueIndex::One);
        answers.end(MacTxQueueIndex::One);
        let (_, completed) = chain.completion(mac, &busy).expect("ended");
        let_go(chain.detach(mac, &arena, busy, completed))
    });
    assert_eq!(answers.is(MacTxQueueIndex::One), QueueIs::Idle);
    assert!(chain.give_back(&idle, held).is_ok());
    let TxIdle { .. } = one;
}

#[test]
fn a_stuck_detach_keeps_the_chain_lent_until_the_stop_s_reset() {
    brand!(stuck);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<stuck::Key, stuck::Tx>();
    let queue = retire_others(queues);
    let handle = handles.remove(0);
    let held = hold(&mut chain, &arena, handle, 8, 10, 0x5a);
    let (log, memories) = journal();
    let queues = log.answers();
    let busy = on_mac(&log, memories, |mac| {
        let busy = start(&mut chain, mac, &arena, queue, idle, &held);
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        queues.stick(QUEUE);
        let (_, completed) = chain.completion(mac, &busy).expect("ended");
        // The fault, and the busy right back.
        let Err(TxDetachStuck {
            fault: MacTxDetachStuck,
            busy,
        }) = chain.detach(mac, &arena, busy, completed)
        else {
            panic!("stuck")
        };
        busy
    });
    // No idle came back: only the stop's reset ends the chain.
    let idle = reclaimed(&mut chain, &arena, busy);
    assert!(chain.give_back(&idle, held).is_ok());
}

#[test]
fn an_abort_releases_only_when_it_found_the_queue_valid() {
    brand!(aborted);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<aborted::Key, aborted::Tx>();
    let queue = retire_others(queues);
    let handle = handles.remove(0);
    let held = hold(&mut chain, &arena, handle, 8, 10, 0x5a);
    let (log, memories) = journal();
    let queues = log.answers();
    // The run's time: each sample a microsecond on, so the abort's settle
    // ends.
    let counter = log.time();
    let (busy, held) = on_mac(&log, memories, |mac| {
        let busy = start(&mut chain, mac, &arena, queue, idle, &held);
        // A timeout-edge abort without its edge writes nothing.
        // The busy right comes back.
        let TxAborted::NoEdge(busy) =
            chain.abort(mac, &arena, busy, MacTxAbortCause::TimeoutEdge, &counter)
        else {
            panic!("no edge")
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        // Published and not yet on the air: VALID set, the abort releases.
        let TxAborted::Released(queue, idle) =
            chain.abort(mac, &arena, busy, MacTxAbortCause::Forced, &counter)
        else {
            panic!("aborted")
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Idle);
        let held = chain.give_back(&idle, held).ok().expect("held again");
        let held = match chain.hold(
            &arena,
            held,
            TxMpdu {
                at: 8,
                length: 10,
                hardware_mic_length: 0,
            },
            TxEntry::default(),
            TxCapacity::Minimal,
        ) {
            Ok(held) => held,
            Err((refused, _)) => panic!("{refused:?}"),
        };
        // On the air: VALID clear, the abort leaves the chain lent.
        let busy = start(&mut chain, mac, &arena, queue, idle, &held);
        queues.take_on_air(QUEUE);
        let TxAborted::OnAir(busy) =
            chain.abort(mac, &arena, busy, MacTxAbortCause::Forced, &counter)
        else {
            panic!("on the air")
        };
        assert_eq!(queues.is(QUEUE), QueueIs::OnAir);
        (busy, held)
    });
    let idle = reclaimed(&mut chain, &arena, busy);
    assert!(chain.give_back(&idle, held).is_ok());
}

#[test]
fn the_reset_holds_every_lent_frame_again_and_leaves_those_held_after_the_start() {
    brand!(reset);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<reset::Key, reset::Tx>();
    let queue = retire_others(queues);
    let first = handles.remove(0);
    let second = handles.remove(0);
    let first = hold(&mut chain, &arena, first, 8, 4, 0x01);
    let (log, memories) = journal();
    let busy = on_mac(&log, memories, |mac| {
        start(&mut chain, mac, &arena, queue, idle, &first)
    });
    // A frame held after the start stays the CPU's, beside the lent one.
    let second = hold(&mut chain, &arena, second, 8, 4, 0x02);
    let idle = reclaimed(&mut chain, &arena, busy);
    let first = chain.give_back(&idle, first).ok().expect("held again");
    let second = chain.give_back(&idle, second).ok().expect("held");
    for (handle, fill) in [(&first, 0x01), (&second, 0x02)] {
        assert_eq!(handle.span().len(), SIZE);
        assert_eq!(&arena.bytes(handle)[8..12], &[fill; 4]);
    }
}

#[test]
fn an_idle_made_twice_meets_a_lent_frame_and_gets_its_proof_back() {
    brand!(twice);
    let Bench {
        mut chain,
        arena,
        mut handles,
        idle,
        queues,
    } = bench::<twice::Key, twice::Tx>();
    let queue = retire_others(queues);
    let handle = handles.remove(0);
    let held = hold(&mut chain, &arena, handle, 8, 4, 0x01);
    let (log, memories) = journal();
    let busy = on_mac(&log, memories, |mac| {
        start(&mut chain, mac, &arena, queue, idle, &held)
    });
    // What the chain's own steps exclude, made here by hand: a second
    // idle while the chain is lent. The lent frame stays lent.
    let forged = TxChainIdle::<twice::Key> {
        _key: core::marker::PhantomData,
    };
    let held = chain.give_back(&forged, held).err().expect("lent");
    let TxChainIdle { .. } = forged;
    let idle = reclaimed(&mut chain, &arena, busy);
    assert!(chain.give_back(&idle, held).is_ok());
}

/// TRIAL (tasks/701): one frame through the queue device and back. The
/// device's views are the only way to its transitions: free, then on the
/// air, then ended, then free again with the buffer's handle and the tag;
/// the queue is published once and detached.
#[test]
fn trial_a_frame_goes_through_the_queue_device_and_comes_back() {
    use super::device::{TxQueueDevice, TxQueueNow, TxSettled, lay_out};

    brand!(device_trial, seats 1);
    let (arena, fresh) = Arena::<device_trial::Tx, BYTES>::claim().unwrap();
    let mut handles: Vec<_> = fresh.collect();
    let (table, chain) = TxTable::<device_trial::Key, 1>::claim::<HostDma>()
        .ok()
        .unwrap();
    let queue = retire_others(TxQueues::opened());
    let place: &'static mut MaybeUninit<
        TxQueueDevice<Queue2, device_trial::Key, device_trial::Tx, u16, SIZE>,
    > = Box::leak(Box::new(MaybeUninit::uninit()));
    let mut device = TxQueueDevice::build(place, table, chain, queue);

    let mut handle = handles.remove(0);
    let mpdu = write_mpdu(&arena, &mut handle, 8, 10, 0x5a);
    let Ok(laid) = lay_out::<_, SIZE, BYTES>(
        &arena,
        handle,
        mpdu,
        TxEntry::default(),
        TxCapacity::Minimal,
    ) else {
        panic!("the frame fits its buffer");
    };
    let (log, memories) = journal();
    let queues = log.answers();
    let (handle, tag) = on_mac(&log, memories, |mac| {
        let TxQueueNow::Free(free) = device.now() else {
            panic!("a built device's queue is free");
        };
        let on_air = free.send(mac, &arena, laid, program(), 7);
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        assert_eq!(on_air.tag(), 7);
        queues.take_on_air(QUEUE);
        let Err(on_air) = on_air.ended(mac) else {
            panic!("no end while the frame is on the air");
        };
        queues.end(QUEUE);
        let Ok(ended) = on_air.ended(mac) else {
            panic!("the end is reported");
        };
        let Ok(TxSettled {
            free: _,
            handle,
            tag,
        }) = ended.settle(mac, &arena)
        else {
            panic!("the detach releases the chain");
        };
        assert_eq!(queues.is(QUEUE), QueueIs::Idle);
        (handle, tag)
    });
    assert_eq!(tag, 7);
    assert!(matches!(device.now(), TxQueueNow::Free(_)));
    assert_eq!(queues.publications(QUEUE), 1);
    assert_eq!(handle.span().len(), SIZE);
    assert_eq!(&arena.bytes(&handle)[8..18], &[0x5a; 10]);
}
