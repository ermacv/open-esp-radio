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

/// TRIAL (tasks/701, the third trial): queue devices over an arena whose
/// buffers each have their own descriptor, linked as chains.
mod linked {
    use super::*;
    use crate::radio::ieee80211::dma::transmit::device::{
        TxAborted, TxAirNow, TxDescriptorsKey, TxFrameEnd, TxLaid, TxLinks, TxNextNow, TxPrefix,
        TxQueueDevice, TxSettlement, lay_out,
    };

    /// A prefix through the last buffer: the whole prepared chain.
    const ALL: TxPrefix<COUNT> =
        TxPrefix::through(oer_portable_bounded::Index::constant::<{ COUNT - 1 }>());
    use crate::radio::ieee80211::tx_queue::Queue0;

    /// One test an arena and its descriptors' key, each with its place.
    macro_rules! linked_brand {
        ($name:ident) => {
            #[allow(unsafe_code, reason = "this crate's own expansion of `arena!`")]
            mod $name {
                use super::super::{HostPlace, ZeroedStatic};
                use crate::radio::ieee80211::dma::transmit::device::TxBufferDescriptors;
                oer_portable_memory::arena! {
                    pub(crate) Tx: window crate::layouts::DmaWindow, count 4, size 64, floor 0,
                        placed by host_place as HostPlace in ".dma.bss.transmit_test";
                }

                /// The arena's descriptors.
                pub(crate) enum Key {}

                static TABLE: ZeroedStatic<TxBufferDescriptors<4>> = ZeroedStatic::new();

                // SAFETY: `TABLE` is this module's, which no other key
                // names, and `try_take` gives its value once.
                unsafe impl crate::radio::ieee80211::dma::transmit::device::TxDescriptorsKey<4>
                    for Key
                {
                    type Brand = Tx;

                    fn claim()
                    -> Option<crate::system::memory::dma_static::Placed<TxBufferDescriptors<4>>>
                    {
                        TABLE
                            .try_take()
                            .map(crate::system::memory::dma_static::Placed::host)
                    }
                }
            }
        };
    }

    pub(super) type Device<K> = TxQueueDevice<Queue2, K, COUNT>;

    /// A device of queue two, the arena's descriptors and links, the arena
    /// and its handles in buffer order.
    pub(super) struct Linked<K: TxDescriptorsKey<COUNT>> {
        pub(super) device: Occupied<'static, Device<K>>,
        pub(super) links: Occupied<'static, TxLinks<K, COUNT>>,
        pub(super) arena: Arena<K::Brand, BYTES>,
        pub(super) handles: Vec<Handle<K::Brand>>,
    }

    pub(super) fn linked<K>() -> Linked<K>
    where
        K: TxDescriptorsKey<COUNT>,
        K::Brand: Brand<Static = HostPlace<ArenaPlace<K::Brand, BYTES>>> + 'static,
    {
        let (arena, fresh) = Arena::<K::Brand, BYTES>::claim().unwrap();
        let links =
            TxLinks::<K, COUNT>::claim::<HostDma>(Box::leak(Box::new(MaybeUninit::uninit())))
                .ok()
                .unwrap();
        let queue = retire_others(TxQueues::opened());
        Linked {
            device: TxQueueDevice::build(Box::leak(Box::new(MaybeUninit::uninit())), queue),
            links,
            arena,
            handles: fresh.collect(),
        }
    }

    /// The frame of `fill`'s ten bytes at eight, laid out in `handle`.
    pub(super) fn laid<B: Brand<Window = DmaWindow>>(
        arena: &Arena<B, BYTES>,
        mut handle: Handle<B>,
        fill: u8,
    ) -> TxLaid<B, SIZE> {
        let mpdu = write_mpdu(arena, &mut handle, 8, 10, fill);
        match lay_out(arena, handle, mpdu, TxEntry::default(), TxCapacity::Minimal) {
            Ok(laid) => laid,
            Err((refused, _)) => panic!("{refused:?}"),
        }
    }

    /// Each handle given back: its fill, its position, its span's length.
    pub(super) fn fills<B: Brand<Window = DmaWindow>>(
        arena: &Arena<B, BYTES>,
        back: &[(Handle<B>, usize)],
    ) -> Vec<(u8, usize, usize)> {
        back.iter()
            .map(|(handle, at)| (arena.bytes(handle)[8], *at, handle.span().len()))
            .collect()
    }

    /// Buffer `buffer`'s address in the arena, as a descriptor holds it.
    pub(super) fn buffer(buffer: u32) -> u32 {
        ARENA_BASE + buffer * SIZE as u32
    }

    /// The descriptor address of buffer `index`.
    pub(super) fn descriptor<K: TxDescriptorsKey<COUNT>>(
        links: &TxLinks<K, COUNT>,
        index: usize,
    ) -> u32 {
        links.address(index).unwrap().address().get()
    }

    /// The prepared chain of `frames` put on the air: the device's views
    /// as they are after it.
    pub(super) fn send_all<K: TxDescriptorsKey<COUNT>, M: MacPlacement>(
        set: &mut Linked<K>,
        mac: &mut WifiMacHal<'_, M>,
        frames: Vec<TxLaid<K::Brand, SIZE>>,
    ) {
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        let (TxAirNow::Free(free), TxNextNow::Empty(empty)) = set.device.now() else {
            panic!("free, nothing prepared");
        };
        let ready = empty.prepare(&mut set.links, &set.arena, first, frames);
        let _ = free.send(ready, ALL, mac, &mut set.links, program());
    }

    /// One frame, then a chain of three: each prepared, linked by its
    /// buffers' own descriptors, published at its first, and back in its
    /// order with its positions and the buffer's full span.
    #[test]
    fn one_frame_then_a_chain_of_three_go_and_come_back_in_order() {
        linked_brand!(three);
        let mut set = linked::<three::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let (log, memories) = journal();
        let queues = log.answers();
        let mut back = Vec::new();
        let one = laid(&set.arena, handles.remove(0), 0x10);
        on_mac(&log, memories, |mac| {
            send_all(&mut set, mac, std::vec![one]);
            assert_eq!(set.links.words()[0], (buffer(0), 0));
            queues.take_on_air(QUEUE);
            queues.end(QUEUE);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let Ok(_) = on_air.ended(mac) else {
                panic!("ended");
            };
            let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                panic!("ended");
            };
            let Ok(_) = ended.settle(
                next,
                mac,
                &mut set.links,
                &set.arena,
                TxSettlement::new(
                    |_| TxFrameEnd::Released,
                    |_, _| {},
                    |handle, at| back.push((handle, at.get())),
                ),
            ) else {
                panic!("the detach releases the chain");
            };
        });
        assert_eq!(fills(&set.arena, &back), [(0x10, 0, SIZE)]);
        // The three in the order 3, 1, 2 of their buffers: the chain's
        // order is its links', not the buffers'.
        let mut handles: Vec<_> = back
            .drain(..)
            .map(|(handle, _)| handle)
            .chain(handles)
            .collect();
        let c = laid(&set.arena, handles.remove(3), 0x33);
        let a = laid(&set.arena, handles.remove(1), 0x11);
        let b = laid(&set.arena, handles.remove(1), 0x22);
        let (log, memories) = journal();
        let queues = log.answers();
        on_mac(&log, memories, |mac| {
            send_all(&mut set, mac, std::vec![c, a, b]);
            let words = set.links.words();
            assert_eq!(words[3], (buffer(3), descriptor(&set.links, 1)));
            assert_eq!(words[1], (buffer(1), descriptor(&set.links, 2)));
            assert_eq!(words[2], (buffer(2), 0));
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            queues.take_on_air(QUEUE);
            queues.end(QUEUE);
            let _ = on_air.ended(mac);
            let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                panic!("ended");
            };
            let Ok(_) = ended.settle(
                next,
                mac,
                &mut set.links,
                &set.arena,
                TxSettlement::new(
                    |_| TxFrameEnd::Released,
                    |_, _| {},
                    |handle, at| back.push((handle, at.get())),
                ),
            ) else {
                panic!("released");
            };
        });
        assert_eq!(
            fills(&set.arena, &back),
            [(0x33, 0, SIZE), (0x11, 1, SIZE), (0x22, 2, SIZE)]
        );
        assert!(matches!(
            set.device.now(),
            (TxAirNow::Free(_), TxNextNow::Empty(_))
        ));
    }

    /// A send asks the queue for its start at the chain's first
    /// descriptor alone: the same accesses as the bare start.
    #[test]
    fn a_send_asks_the_queue_for_its_start_alone() {
        linked_brand!(start);
        let mut set = linked::<start::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let b = laid(&set.arena, handles.remove(1), 0x22);
        let a = laid(&set.arena, handles.remove(0), 0x11);
        let head = set.links.address(1).unwrap();
        let mut frames = Some(std::vec![b, a]);
        let difference = compare_runs(
            || MacTransmitQueues::new(AsWritten),
            |log| {
                let memories = RadioMemories::new(log, 0);
                on_mac(log, memories, |mac| {
                    send_all(&mut set, mac, frames.take().unwrap())
                });
            },
            |log| {
                let memories = RadioMemories::new(log, 0);
                on_mac(log, memories, |mac| {
                    mac.registers().start_chain_mac_tx(QUEUE, head, program());
                });
            },
        );
        assert_eq!(difference, None);
    }

    /// A chain of three prepared, then three sends of one frame each: each
    /// send cuts the chain after its first frame, the rest stays prepared;
    /// three starts, each frame back at position zero, in the chain's order.
    #[test]
    fn three_singles_from_one_prepared_chain() {
        linked_brand!(singles);
        let mut set = linked::<singles::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let mut frames = [0xc0, 0xc1, 0xc2]
            .into_iter()
            .map(|fill| laid(&set.arena, handles.remove(0), fill));
        let first = frames.next().unwrap();
        let (log, memories) = journal();
        let queues = log.answers();
        let mut back = Vec::new();
        on_mac(&log, memories, |mac| {
            let (_, TxNextNow::Empty(empty)) = set.device.now() else {
                panic!("nothing prepared");
            };
            let _ = empty.prepare(&mut set.links, &set.arena, first, frames);
            for _ in 0..3 {
                let (TxAirNow::Free(free), TxNextNow::Ready(ready)) = set.device.now() else {
                    panic!("free, a chain prepared");
                };
                let _ = free.send(ready, TxPrefix::SINGLE, mac, &mut set.links, program());
                queues.take_on_air(QUEUE);
                queues.end(QUEUE);
                let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                    panic!("on the air");
                };
                let _ = on_air.ended(mac);
                let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                    panic!("ended");
                };
                let Ok(_) = ended.settle(
                    next,
                    mac,
                    &mut set.links,
                    &set.arena,
                    TxSettlement::new(
                        |_| TxFrameEnd::Released,
                        |_, _| {},
                        |handle, at| back.push((handle, at.get())),
                    ),
                ) else {
                    panic!("released");
                };
            }
        });
        assert_eq!(queues.publications(QUEUE), 3, "one start a frame");
        assert_eq!(
            fills(&set.arena, &back),
            [(0xc0, 0, SIZE), (0xc1, 0, SIZE), (0xc2, 0, SIZE)]
        );
        assert!(matches!(
            set.device.now(),
            (TxAirNow::Free(_), TxNextNow::Empty(_))
        ));
        assert!(set.links.words().iter().all(|w| w.1 == 0), "every link End");
    }

    /// A settlement keeps the frames it is told to keep, in their order,
    /// as the next chain, linked before a chain prepared while the first
    /// was on the air; the others come back with their positions.
    #[test]
    fn kept_frames_stay_linked_first_of_the_next_chain_before_a_prepared_one() {
        linked_brand!(kept);
        let mut set = linked::<kept::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let frames: Vec<_> = [0xa0, 0xa1, 0xa2]
            .into_iter()
            .map(|fill| laid(&set.arena, handles.remove(0), fill))
            .collect();
        let later = laid(&set.arena, handles.remove(0), 0xb0);
        let (log, memories) = journal();
        let queues = log.answers();
        let mut back = Vec::new();
        let mut rewritten = Vec::new();
        on_mac(&log, memories, |mac| {
            send_all(&mut set, mac, frames);
            // The next chain, prepared while the first is on the air.
            let (_, TxNextNow::Empty(empty)) = set.device.now() else {
                panic!("nothing prepared");
            };
            let _ = empty.prepare(&mut set.links, &set.arena, later, core::iter::empty());
            queues.take_on_air(QUEUE);
            queues.end(QUEUE);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let _ = on_air.ended(mac);
            let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                panic!("ended");
            };
            let Ok(_) = ended.settle(
                next,
                mac,
                &mut set.links,
                &set.arena,
                TxSettlement::new(
                    |at| match at.get() {
                        0 | 2 => TxFrameEnd::Kept,
                        _ => TxFrameEnd::Released,
                    },
                    |handle, at| {
                        rewritten.push(at.get());
                        set.arena.bytes_mut(handle)[9] |= 0x08;
                    },
                    |handle, at| back.push((handle, at.get())),
                ),
            ) else {
                panic!("released");
            };
        });
        assert_eq!(fills(&set.arena, &back), [(0xa1, 1, SIZE)]);
        // The next chain: buffer 0, then 2, then the prepared 3.
        let words = set.links.words();
        assert_eq!(words[0].1, descriptor(&set.links, 2));
        assert_eq!(words[2].1, descriptor(&set.links, 3));
        assert_eq!(words[3].1, 0);
        let (log, memories) = journal();
        let queues = log.answers();
        back.clear();
        on_mac(&log, memories, |mac| {
            let (TxAirNow::Free(free), TxNextNow::Ready(ready)) = set.device.now() else {
                panic!("free, the kept chain ready");
            };
            let _ = free.send(ready, ALL, mac, &mut set.links, program());
            queues.take_on_air(QUEUE);
            queues.end(QUEUE);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let _ = on_air.ended(mac);
            let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                panic!("ended");
            };
            let Ok(_) = ended.settle(
                next,
                mac,
                &mut set.links,
                &set.arena,
                TxSettlement::new(
                    |_| TxFrameEnd::Released,
                    |_, _| {},
                    |handle, at| back.push((handle, at.get())),
                ),
            ) else {
                panic!("released");
            };
        });
        assert_eq!(
            fills(&set.arena, &back),
            [(0xa0, 0, SIZE), (0xa2, 1, SIZE), (0xb0, 2, SIZE)]
        );
        assert_eq!(
            rewritten,
            [0, 2],
            "each kept frame lent to the rewrite once"
        );
        let retry: Vec<_> = back
            .iter()
            .map(|(handle, _)| set.arena.bytes(handle)[9])
            .collect();
        assert_eq!(
            retry,
            [0xa0 | 0x08, 0xa2 | 0x08, 0xb0],
            "the kept frames' Retry bit"
        );
    }

    /// The abort gives the chain back with its positions only when it found
    /// VALID set; without an edge or on the air it gives nothing.
    #[test]
    fn an_abort_gives_the_chain_back_only_when_it_found_the_queue_valid() {
        linked_brand!(aborts);
        let mut set = linked::<aborts::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let first = laid(&set.arena, handles.remove(0), 0x11);
        let second = laid(&set.arena, handles.remove(0), 0x12);
        let again = laid(&set.arena, handles.remove(0), 0x22);
        let (log, memories) = journal();
        let queues = log.answers();
        let counter = log.time();
        let mut back = Vec::new();
        on_mac(&log, memories, |mac| {
            send_all(&mut set, mac, std::vec![first, second]);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let TxAborted::NoEdge(on_air) = on_air.abort(
                mac,
                &mut set.links,
                &set.arena,
                MacTxAbortCause::TimeoutEdge,
                &counter,
                |_, _| panic!("nothing back without an edge"),
            ) else {
                panic!("no edge");
            };
            let TxAborted::Released(_) = on_air.abort(
                mac,
                &mut set.links,
                &set.arena,
                MacTxAbortCause::Forced,
                &counter,
                |handle, at| back.push((handle, at.get())),
            ) else {
                panic!("published, not yet on the air: released");
            };
            assert_eq!(queues.is(QUEUE), QueueIs::Idle);
            send_all(&mut set, mac, std::vec![again]);
            queues.take_on_air(QUEUE);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let TxAborted::OnAir(_) = on_air.abort(
                mac,
                &mut set.links,
                &set.arena,
                MacTxAbortCause::Forced,
                &counter,
                |_, _| panic!("nothing back on the air"),
            ) else {
                panic!("on the air");
            };
        });
        assert!(matches!(set.device.now(), (TxAirNow::OnAir(_), _)));
        assert_eq!(fills(&set.arena, &back), [(0x11, 0, SIZE), (0x12, 1, SIZE)]);
    }

    /// A stuck detach gives nothing and leaves the air ended; the stop by
    /// the reset gives the ended chain and the prepared one back, each in
    /// its order, and a device is built again in the place.
    #[test]
    fn a_stuck_detach_gives_nothing_until_the_stop_which_gives_both_chains() {
        linked_brand!(stuck);
        let mut set = linked::<stuck::Key>();
        let mut handles = core::mem::take(&mut set.handles);
        let first = laid(&set.arena, handles.remove(0), 0x33);
        let second = laid(&set.arena, handles.remove(0), 0x34);
        let later = laid(&set.arena, handles.remove(0), 0x44);
        let (log, memories) = journal();
        let queues = log.answers();
        on_mac(&log, memories, |mac| {
            send_all(&mut set, mac, std::vec![first, second]);
            let (_, TxNextNow::Empty(empty)) = set.device.now() else {
                panic!("nothing prepared");
            };
            let _ = empty.prepare(&mut set.links, &set.arena, later, core::iter::empty());
            queues.take_on_air(QUEUE);
            queues.end(QUEUE);
            queues.stick(QUEUE);
            let (TxAirNow::OnAir(on_air), _) = set.device.now() else {
                panic!("on the air");
            };
            let _ = on_air.ended(mac);
            for _ in 0..2 {
                let (TxAirNow::Ended(ended, _), next) = set.device.now() else {
                    panic!("ended");
                };
                let Err((MacTxDetachStuck, _, _)) = ended.settle(
                    next,
                    mac,
                    &mut set.links,
                    &set.arena,
                    TxSettlement::new(
                        |_| TxFrameEnd::Released,
                        |_, _| {},
                        |_, _| panic!("nothing back"),
                    ),
                ) else {
                    panic!("stuck");
                };
            }
        });
        let mut back = Vec::new();
        let Linked {
            device,
            mut links,
            arena,
            ..
        } = set;
        let place = TxQueueDevice::stop(
            device,
            &mut links,
            &arena,
            stop_reset().split().two,
            |handle, at| {
                back.push((handle, at.get()));
            },
        );
        assert_eq!(
            fills(&arena, &back),
            [(0x33, 0, SIZE), (0x34, 1, SIZE), (0x44, 0, SIZE)]
        );
        assert_eq!(links.words()[0].1, 0, "a released buffer's link is zero");
        let queue = retire_others(TxQueues::opened());
        let mut device = TxQueueDevice::build(place, queue);
        assert!(matches!(
            device.now(),
            (TxAirNow::Free(_), TxNextNow::Empty(_))
        ));
    }

    /// One table of descriptors an arena: claimed once; and one device
    /// type for every queue.
    #[test]
    fn an_arena_s_descriptors_are_claimed_once_and_serve_any_queue() {
        linked_brand!(once);
        let _set = linked::<once::Key>();
        assert_eq!(
            TxLinks::<once::Key, COUNT>::claim::<HostDma>(Box::leak(Box::new(
                MaybeUninit::uninit()
            )))
            .err(),
            Some(TxTableRefused::Claimed)
        );
        let TxQueues { zero, .. } = TxQueues::opened();
        let mut other: Occupied<'_, TxQueueDevice<Queue0, once::Key, COUNT>> =
            TxQueueDevice::build(Box::leak(Box::new(MaybeUninit::uninit())), zero);
        assert!(matches!(
            other.now(),
            (TxAirNow::Free(_), TxNextNow::Empty(_))
        ));
    }
}
