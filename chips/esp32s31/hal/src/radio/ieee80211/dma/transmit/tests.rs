extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_bounded::Index;
use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, ArenaPlace, Brand, Handle, PlacedStatic};
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_portable_settle::SettleCounter;
use oer_portable_time_virtual::VirtualCounter;

use super::{
    Abort, TxAborted, TxChain, TxChainParts, TxDescriptors, TxEngine, TxHoldRefused, TxMpdu,
    TxTable,
};
use crate::layouts::{DmaRef, DmaWindow, WifiTxDmaDescriptor};
use crate::radio::ieee80211::dma::space::{HOST_ARENA_BASE, HostDma};
use crate::radio::ieee80211::registers::{
    MacHtAmpduCompletionObservation, MacInterface, MacLegacyRate, MacLegacyTxParameters,
    MacLegacyTxProgram, MacLegacyTxResponse, MacTxAbortCause, MacTxCompletionObservation,
    MacTxControlFrame, MacTxDetachStuck, MacTxProgram, MacTxProtection,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry, TxFrameRefused};
use crate::radio::ieee80211::tx_queue::{
    Queue2, TxBusy, TxIdle, TxQueues, TxReset, TxRight, TxStopReset,
};
use crate::system::memory::dma_static::Placed;
use crate::types::MacTxQueueIndex;

/// What the model of the queues was asked, in order.
#[derive(Debug, Eq, PartialEq)]
enum Asked {
    Start { queue: MacTxQueueIndex, head: u32 },
    Completion(MacTxQueueIndex),
    BlockAckCompletion(MacTxQueueIndex),
    Detach(MacTxQueueIndex),
    Abort(MacTxQueueIndex, MacTxAbortCause),
}

/// The MAC's transmit queues as the chain sees them: each call recorded,
/// each answer the test's.
pub(crate) struct ModelQueues {
    asked: Vec<Asked>,
    completion: Option<MacTxCompletionObservation>,
    detach: Result<(), MacTxDetachStuck>,
    abort: Abort,
}

impl Default for ModelQueues {
    fn default() -> Self {
        Self {
            asked: Vec::new(),
            completion: None,
            detach: Ok(()),
            abort: Abort::Aborted,
        }
    }
}

impl TxEngine for ModelQueues {
    fn start(
        &mut self,
        queue: MacTxQueueIndex,
        head: DmaRef<WifiTxDmaDescriptor>,
        _program: MacTxProgram,
    ) {
        self.asked.push(Asked::Start {
            queue,
            head: head.address().get(),
        });
    }

    fn completion(&mut self, queue: MacTxQueueIndex) -> Option<MacTxCompletionObservation> {
        self.asked.push(Asked::Completion(queue));
        self.completion.take()
    }

    fn block_ack_completion(
        &mut self,
        queue: MacTxQueueIndex,
    ) -> Option<MacHtAmpduCompletionObservation> {
        self.asked.push(Asked::BlockAckCompletion(queue));
        None
    }

    fn detach(&mut self, queue: MacTxQueueIndex) -> Result<(), MacTxDetachStuck> {
        self.asked.push(Asked::Detach(queue));
        self.detach
    }

    fn abort<K: SettleCounter + ?Sized>(
        &mut self,
        queue: MacTxQueueIndex,
        cause: MacTxAbortCause,
        _counter: &K,
    ) -> Abort {
        self.asked.push(Asked::Abort(queue, cause));
        self.abort
    }
}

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

/// One test a brand: a brand's place is claimed once.
macro_rules! brand {
    ($name:ident) => {
        #[allow(unsafe_code, reason = "this crate's own expansion of `arena!`")]
        mod $name {
            use super::{HostPlace, ZeroedStatic};
            oer_portable_memory::arena! {
                pub(crate) Tx: window crate::layouts::DmaWindow, count 4, size 64, floor 0,
                    placed by host_place as HostPlace in ".dma.bss.transmit_test";
            }
        }
    };
}

type Chain<B> = TxChain<B, BYTES, SIZE, SEATS, Queue2>;

/// The chain over its own brand, built, with every handle of its arena,
/// the four rights of an opening and the reset of its stop.
struct Bench<B: Brand<Window = DmaWindow> + 'static> {
    chain: Occupied<'static, Chain<B>>,
    handles: Vec<Handle<B>>,
    queues: TxQueues,
    engine: ModelQueues,
}

fn bench<B: Brand<Window = DmaWindow, Static = HostPlace<ArenaPlace<B, BYTES>>>>() -> Bench<B> {
    let (arena, fresh) = Arena::<B, BYTES>::claim().unwrap();
    let table: &'static mut TxDescriptors<SEATS> =
        Box::leak(Box::new(bytemuck::Zeroable::zeroed()));
    let table = TxTable::place::<HostDma>(Placed::host(table)).ok().unwrap();
    let place: &'static mut MaybeUninit<Chain<B>> = Box::leak(Box::new(MaybeUninit::uninit()));
    Bench {
        chain: TxChain::build(place, TxChainParts { table, arena }),
        handles: fresh.collect(),
        queues: TxQueues::opened(),
        engine: ModelQueues::default(),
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
    chain: &Chain<B>,
    handle: &mut Handle<B>,
    at: usize,
    length: usize,
    fill: u8,
) -> TxMpdu {
    chain.arena().bytes_mut(handle)[at..at + length].fill(fill);
    TxMpdu {
        at,
        length,
        hardware_mic_length: 0,
    }
}

fn hold<B: Brand<Window = DmaWindow>>(
    chain: &mut Chain<B>,
    mut handle: Handle<B>,
    at: usize,
    length: usize,
    fill: u8,
) -> Index<SEATS> {
    let mpdu = write_mpdu(chain, &mut handle, at, length, fill);
    match chain.hold(handle, mpdu, TxEntry::default(), TxCapacity::Minimal) {
        Ok(seat) => seat,
        Err((refused, _)) => panic!("{refused:?}"),
    }
}

fn reset_part() -> TxReset<Queue2> {
    TxStopReset { _private: () }.split().two
}

/// The descriptors' buffer and next words, by seat.
fn words<B: Brand<Window = DmaWindow>>(chain: &Chain<B>) -> Vec<(u32, u32)> {
    chain
        .table
        .descriptors
        .chain
        .iter()
        .map(|descriptor| (descriptor.buffer_address(), descriptor.next_address()))
        .collect()
}

fn link<B: Brand<Window = DmaWindow>>(chain: &Chain<B>, seat: usize) -> u32 {
    chain.table.links[seat].address().get()
}

fn busy_after_start<B: Brand<Window = DmaWindow>>(
    chain: &mut Chain<B>,
    engine: &mut ModelQueues,
    idle: TxIdle<Queue2>,
) -> TxBusy<Queue2> {
    match chain.start(engine, idle, program()) {
        Ok(busy) => busy,
        Err(_) => panic!("a frame is held"),
    }
}

#[test]
fn a_start_lends_the_held_frames_in_seat_order_from_their_entries() {
    brand!(lends);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<lends::Tx>();
    // Three seats hold frames; seat 1 is given back: the chain is seats 0
    // and 2, linked past the empty one.
    let first = handles.remove(0);
    let second = handles.remove(0);
    let third = handles.remove(0);
    assert_eq!(hold(&mut chain, first, 20, 10, 0x11).get(), 0);
    let given = hold(&mut chain, second, 12, 4, 0x22);
    assert_eq!(hold(&mut chain, third, 8, 6, 0x33).get(), 2);
    assert!(chain.give_back(given).is_some());
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    // Each buffer is lent from its entry: the MPDU's start less eight.
    assert_eq!(
        words(&chain),
        [
            (ARENA_BASE + 12, link(&chain, 2)),
            (0, 0),
            (ARENA_BASE + 2 * SIZE as u32, 0),
        ]
    );
    assert_eq!(
        engine.asked,
        [Asked::Start {
            queue: MacTxQueueIndex::Two,
            head: link(&chain, 0),
        }]
    );
    // Lent, a seat gives nothing back.
    assert!(chain.give_back(Index::FIRST).is_none());
    chain.reclaim(reset_part(), TxRight::Busy(busy));
    let TxQueues {
        zero, one, three, ..
    } = queues;
    let resets = TxStopReset { _private: () }.split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.three.retire(three);
}

#[test]
fn a_hold_goes_after_the_last_frame_so_the_seats_order_is_the_holds_order() {
    brand!(order);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<order::Tx>();
    let first = handles.remove(0);
    let second = handles.remove(0);
    let third = handles.remove(0);
    let fourth = handles.remove(0);
    assert_eq!(hold(&mut chain, first, 8, 4, 0x11).get(), 0);
    let middle = hold(&mut chain, second, 8, 4, 0x22);
    // The first two are held; the second is given back, and the next hold
    // goes after the first, into the seat the second left: no frame is
    // held after it.
    let _second = chain.give_back(middle).expect("held");
    assert_eq!(hold(&mut chain, third, 8, 4, 0x33).get(), 1);
    // A hole in the middle is passed over and not filled: the next hold
    // goes after the last frame held.
    let third = chain.give_back(Index::FIRST).expect("held");
    assert_eq!(hold(&mut chain, fourth, 8, 4, 0x44).get(), 2);
    // Seat 2 is the last: the hole in front of it takes nothing.
    match chain.hold(
        third,
        TxMpdu {
            at: 8,
            length: 4,
            hardware_mic_length: 0,
        },
        TxEntry::default(),
        TxCapacity::Minimal,
    ) {
        Err((TxHoldRefused::Full, _third)) => {}
        _ => panic!("the hole before the last frame is not filled"),
    }
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    // On the air: the frame held at seat 1, then the one at seat 2.
    assert_eq!(
        engine.asked,
        [Asked::Start {
            queue: MacTxQueueIndex::Two,
            head: link(&chain, 1)
        }]
    );
    assert_eq!(words(&chain)[1].1, link(&chain, 2));
    chain.reclaim(reset_part(), TxRight::Busy(busy));
    let TxQueues {
        zero, one, three, ..
    } = queues;
    let resets = TxStopReset { _private: () }.split();
    resets.zero.retire(zero);
    resets.one.retire(one);
    resets.three.retire(three);
}

#[test]
fn a_start_with_nothing_held_gives_its_right_back_and_writes_nothing() {
    brand!(nothing);
    let Bench {
        mut chain,
        queues,
        mut engine,
        ..
    } = bench::<nothing::Tx>();
    let before = words(&chain);
    let idle = match chain.start(&mut engine, queues.two, program()) {
        Ok(_) => panic!("nothing is held"),
        Err(idle) => idle,
    };
    assert_eq!(words(&chain), before);
    assert!(engine.asked.is_empty());
    chain.reclaim(reset_part(), TxRight::Idle(idle));
}

#[test]
fn a_full_chain_or_a_frame_without_its_entry_room_gives_the_handle_back_unwritten() {
    brand!(refused);
    let Bench {
        mut chain,
        mut handles,
        queues,
        ..
    } = bench::<refused::Tx>();
    let mut short = handles.remove(0);
    let mpdu = write_mpdu(&chain, &mut short, 4, 4, 0x44);
    let before = chain.arena().bytes(&short).to_vec();
    let (refusal, short) = chain
        .hold(short, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(refusal, TxHoldRefused::NoEntryRoom);
    assert_eq!(chain.arena().bytes(&short), before);
    // The entry, 53 bytes and the FCS are one more than the buffer.
    let mut long = short;
    let mpdu = write_mpdu(&chain, &mut long, 8, 53, 0x55);
    let before = chain.arena().bytes(&long).to_vec();
    let (refusal, long) = chain
        .hold(long, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(
        refusal,
        TxHoldRefused::Frame(TxFrameRefused::BufferTooSmall)
    );
    assert_eq!(chain.arena().bytes(&long), before);
    for _ in 0..SEATS {
        let handle = handles.remove(0);
        let _ = hold(&mut chain, handle, 8, 4, 0x66);
    }
    let mut last = long;
    let mpdu = write_mpdu(&chain, &mut last, 8, 4, 0x77);
    let (refusal, _) = chain
        .hold(last, mpdu, TxEntry::default(), TxCapacity::Minimal)
        .err()
        .unwrap();
    assert_eq!(refusal, TxHoldRefused::Full);
    chain.reclaim(reset_part(), TxRight::Idle(queues.two));
}

#[test]
fn the_detach_after_a_completion_holds_every_frame_again_for_another_start() {
    brand!(detached);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<detached::Tx>();
    let handle = handles.remove(0);
    let seat = hold(&mut chain, handle, 8, 10, 0x5a);
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    assert!(chain.completion(&mut engine, &busy).is_none());
    engine.completion = Some(MacTxCompletionObservation::new_model(0, 0));
    let (observation, completed) = chain.completion(&mut engine, &busy).unwrap();
    assert_eq!(observation.status(), 0);
    let idle = match chain.detach(&mut engine, busy, completed) {
        Ok(idle) => idle,
        Err(_) => panic!("the queue let go"),
    };
    // Held again: a second start lends the same frame from the same entry.
    let busy = busy_after_start(&mut chain, &mut engine, idle);
    assert_eq!(words(&chain)[0].0, ARENA_BASE);
    engine.completion = Some(MacTxCompletionObservation::new_model(0, 0));
    let (_, completed) = chain.completion(&mut engine, &busy).unwrap();
    let idle = chain.detach(&mut engine, busy, completed).ok().unwrap();
    // Given back, the handle is the one held: its span and its bytes.
    let handle = chain.give_back(seat).unwrap();
    assert_eq!(handle.span().len(), SIZE);
    assert_eq!(&chain.arena().bytes(&handle)[8..18], &[0x5a; 10]);
    assert_eq!(
        engine.asked,
        [
            Asked::Start {
                queue: MacTxQueueIndex::Two,
                head: link(&chain, 0),
            },
            Asked::Completion(MacTxQueueIndex::Two),
            Asked::Completion(MacTxQueueIndex::Two),
            Asked::Detach(MacTxQueueIndex::Two),
            Asked::Start {
                queue: MacTxQueueIndex::Two,
                head: link(&chain, 0),
            },
            Asked::Completion(MacTxQueueIndex::Two),
            Asked::Detach(MacTxQueueIndex::Two),
        ]
    );
    chain.reclaim(reset_part(), TxRight::Idle(idle));
}

#[test]
fn a_stuck_detach_keeps_the_chain_lent_and_its_right_busy() {
    brand!(stuck);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<stuck::Tx>();
    let handle = handles.remove(0);
    let seat = hold(&mut chain, handle, 8, 10, 0x5a);
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    engine.completion = Some(MacTxCompletionObservation::new_model(0, 0));
    engine.detach = Err(MacTxDetachStuck);
    let (_, completed) = chain.completion(&mut engine, &busy).unwrap();
    let (MacTxDetachStuck, busy) = chain.detach(&mut engine, busy, completed).err().unwrap();
    assert!(chain.give_back(seat).is_none());
    // Only the stop's reset ends it.
    chain.reclaim(reset_part(), TxRight::Busy(busy));
    assert!(chain.give_back(seat).is_some());
}

#[test]
fn an_abort_releases_only_when_it_found_the_queue_valid() {
    brand!(aborted);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<aborted::Tx>();
    let counter = VirtualCounter::new(0, 0);
    let handle = handles.remove(0);
    let seat = hold(&mut chain, handle, 8, 10, 0x5a);
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    engine.abort = Abort::NoEdge;
    let TxAborted::NoEdge(busy) =
        chain.abort(&mut engine, busy, MacTxAbortCause::TimeoutEdge, &counter)
    else {
        panic!("no edge")
    };
    engine.abort = Abort::OnAir;
    let TxAborted::OnAir(busy) = chain.abort(&mut engine, busy, MacTxAbortCause::Forced, &counter)
    else {
        panic!("on the air")
    };
    assert!(chain.give_back(seat).is_none());
    engine.abort = Abort::Aborted;
    let TxAborted::Released(idle) =
        chain.abort(&mut engine, busy, MacTxAbortCause::Forced, &counter)
    else {
        panic!("aborted")
    };
    assert!(chain.give_back(seat).is_some());
    chain.reclaim(reset_part(), TxRight::Idle(idle));
}

#[test]
fn taken_apart_after_the_reset_every_frame_goes_home() {
    brand!(apart);
    let Bench {
        mut chain,
        mut handles,
        queues,
        mut engine,
    } = bench::<apart::Tx>();
    let first = handles.remove(0);
    let second = handles.remove(0);
    let _ = hold(&mut chain, first, 8, 4, 0x01);
    let busy = busy_after_start(&mut chain, &mut engine, queues.two);
    // A frame held after the start stays the CPU's, beside the lent one.
    let _ = hold(&mut chain, second, 8, 4, 0x02);
    let mut home = Vec::new();
    let (TxChainParts { arena, .. }, _place) =
        TxChain::take_apart(chain, reset_part(), TxRight::Busy(busy), |handle| {
            home.push(handle)
        });
    assert_eq!(home.len(), 2);
    for handle in &home {
        assert_eq!(handle.span().len(), SIZE);
        assert_eq!(arena.bytes(handle).len(), SIZE);
    }
}
