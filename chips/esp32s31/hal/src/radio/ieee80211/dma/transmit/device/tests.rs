extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::vec::Vec;

use oer_portable_memory::Occupied;
use oer_portable_memory::arena::{Arena, ArenaPlace, Brand, Handle, PlacedStatic};
use oer_portable_memory::zeroed::ZeroedStatic;
use oer_tools_test_journal::{AsWritten, Direction, JournalLog};

use super::{
    TxAborted, TxAirNow, TxDescriptorsKey, TxFrames, TxLaid, TxLaidMpdu, TxLanes, TxPublication,
    TxQueueDevice,
};
use crate::layouts::{DmaRef, WifiTxMetadataEntry};
use crate::radio::ieee80211::dma::space::{HOST_ARENA_BASE, HostDma};
use crate::radio::ieee80211::mac::WifiMacHal;
use crate::radio::ieee80211::registers::journal::with_mac;
use crate::radio::ieee80211::registers::tx::model::{MacTransmitQueues, QueueIs};
use crate::radio::ieee80211::registers::{
    MacInterface, MacLegacyRate, MacLegacyTxParameters, MacLegacyTxProgram, MacLegacyTxResponse,
    MacTxAbortCause, MacTxControlFrame, MacTxDetachStuck, MacTxProgram, MacTxProtection,
};
use crate::radio::ieee80211::tx_frame::{TxCapacity, TxEntry};
use crate::radio::ieee80211::tx_queue::{Queue1, Queue2, TxIdle, TxQueues, TxStopReset};
use crate::radio::phy::registers::journal::RadioMemories;
use crate::types::MacTxQueueIndex;

type Queues = MacTransmitQueues<AsWritten>;
type Log = JournalLog<Queues>;
type OnJournal<'a> = crate::radio::phy::registers::journal::JournalPlacement<
    'a,
    Queues,
    oer_tools_test_journal::Unmarked,
>;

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

const QUEUE: MacTxQueueIndex = MacTxQueueIndex::Two;
const ARENA_BASE: u32 = HOST_ARENA_BASE + 0x2_0000;
const SIZE: usize = 64;
const COUNT: usize = 64;
const BYTES: usize = COUNT * SIZE;
const MPDU: usize = 24;

pub(crate) struct HostPlace<T: 'static>(ZeroedStatic<T>);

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

/// One test a brand and its descriptor key, each with its place.
macro_rules! brand {
    ($name:ident) => {
        #[allow(unsafe_code, reason = "this crate's own expansion of `arena!`")]
        mod $name {
            use super::{HostPlace, ZeroedStatic};
            oer_portable_memory::arena! {
                pub(crate) Tx: window crate::layouts::DmaWindow, count 64, size 64, floor 0,
                    placed by host_place as HostPlace in ".dma.bss.transmit_test";
            }

            pub(crate) enum Key {}

            static TABLE: ZeroedStatic<super::super::TxBufferDescriptors<64>> = ZeroedStatic::new();

            // SAFETY: `TABLE` is this module's, which no other key names,
            // and `try_take` gives its value once.
            unsafe impl super::TxDescriptorsKey<64> for Key {
                type Brand = Tx;

                fn claim() -> Option<
                    crate::system::memory::dma_static::Placed<
                        super::super::TxBufferDescriptors<64>,
                    >,
                > {
                    TABLE
                        .try_take()
                        .map(crate::system::memory::dma_static::Placed::host)
                }
            }
        }
    };
}

/// A frame's record as the sender keeps it: its number.
type Record = u16;
type Lanes<K> = TxLanes<K, Record, COUNT>;
type Device = TxQueueDevice<Queue2, Record>;

struct Bench<K: TxDescriptorsKey<COUNT>> {
    lanes: Occupied<'static, Lanes<K>>,
    device: Occupied<'static, Device>,
    arena: Arena<K::Brand, BYTES>,
    handles: Vec<Handle<K::Brand>>,
}

fn bench<K>() -> Bench<K>
where
    K: TxDescriptorsKey<COUNT>,
    K::Brand: Brand<Static = HostPlace<ArenaPlace<K::Brand, BYTES>>>,
{
    let (arena, fresh) = Arena::<K::Brand, BYTES>::claim().unwrap();
    let lanes: &'static mut MaybeUninit<Lanes<K>> = Box::leak(Box::new(MaybeUninit::uninit()));
    let lanes = Lanes::<K>::claim::<HostDma, BYTES>(lanes, &arena)
        .ok()
        .unwrap();
    let place: &'static mut MaybeUninit<Device> = Box::leak(Box::new(MaybeUninit::uninit()));
    let TxQueues { two, .. } = TxQueues::opened();
    Bench {
        lanes,
        device: TxQueueDevice::build(place, two),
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

/// Every handle laid out with an MPDU of [`MPDU`] bytes each its number:
/// the frames with their records.
fn laid<K: TxDescriptorsKey<COUNT>>(
    lanes: &Lanes<K>,
    arena: &Arena<K::Brand, BYTES>,
    handles: Vec<Handle<K::Brand>>,
) -> Vec<(TxLaid<K::Brand>, Record)> {
    handles
        .into_iter()
        .zip(0..)
        .map(|(mut handle, record)| {
            arena.bytes_mut(&mut handle)[8..8 + MPDU].fill(record as u8);
            let mpdu = TxLaidMpdu {
                length: MPDU,
                hardware_mic_length: 0,
            };
            let laid = lanes
                .lay(arena, handle, mpdu, TxEntry::default(), TxCapacity::Minimal)
                .ok()
                .unwrap();
            (laid, record)
        })
        .collect()
}

/// Each descriptor's three words.
fn words<K: TxDescriptorsKey<COUNT>>(lanes: &Lanes<K>) -> Vec<(u32, u32, u32)> {
    lanes
        .descriptors
        .at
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

use oer_portable_mmio::LayoutWord;

#[test]
fn a_send_of_64_frames_writes_one_link_word_a_frame_and_the_settlement_gives_each_back() {
    brand!(sixty_four);
    let Bench {
        mut lanes,
        mut device,
        arena,
        handles,
    } = bench::<sixty_four::Key>();
    // The claim wrote each descriptor's buffer word, its buffer's floor,
    // once for the table's life.
    for (at, (control, buffer, next)) in words(&lanes).iter().enumerate() {
        assert_eq!((*control, *next), (0, 0));
        assert_eq!(*buffer, ARENA_BASE + (at * SIZE) as u32);
    }
    let frames = laid(&lanes, &arena, handles);
    // The layout wrote each descriptor's control word, no link.
    let before = words(&lanes);
    for (at, (control, buffer, next)) in before.iter().enumerate() {
        assert_ne!(*control, 0);
        assert_eq!(*buffer, ARENA_BASE + (at * SIZE) as u32);
        assert_eq!(*next, 0);
    }
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        let before_send = log.accesses().len();
        let on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication {
                single: false,
                delimiters: 3,
            },
            TxFrames {
                first,
                rest: frames,
            },
        );
        let writes = log.accesses()[before_send..]
            .iter()
            .filter(|access| access.direction == Direction::Write)
            .count();
        // The registers the queue's start writes: twenty, none a frame
        // (the chain's own words are memory: one link word a frame).
        assert_eq!(writes, 20);
        assert_eq!(queues.is(QUEUE), QueueIs::Published);
        queues.take_on_air(QUEUE);
        let on_air = on_air.ended(mac).err().expect("no end yet");
        queues.end(QUEUE);
        let (ended, _completion) = on_air.ended(mac).ok().expect("ended");
        // The descriptors: control and buffer as laid, each linked to the
        // next, the last one's link zero.
        let after = words(&lanes);
        for (at, ((control, buffer, next), (laid_control, laid_buffer, _))) in
            after.iter().zip(&before).enumerate()
        {
            assert_eq!((control, buffer), (laid_control, laid_buffer));
            let expected = match at + 1 {
                COUNT => 0,
                following => lanes.addresses[following].address().get(),
            };
            assert_eq!(*next, expected, "descriptor {at}");
        }
        assert!(
            ended
                .settle(mac, &mut lanes, &arena, |laid, record| back
                    .push((laid.into_handle(), record)))
                .is_ok()
        );
    });
    assert_eq!(queues.is(QUEUE), QueueIs::Idle);
    assert_eq!(
        back.iter().map(|(_, record)| *record).collect::<Vec<_>>(),
        (0..COUNT as u16).collect::<Vec<_>>()
    );
    for (handle, record) in &back {
        let bytes = arena.bytes(handle);
        assert_eq!(handle.span().len(), SIZE);
        assert_eq!(&bytes[8..8 + MPDU], &[*record as u8; MPDU]);
        // The send wrote the publication's fields into the entry.
        let head: &[u8; 8] = bytes[..8].try_into().unwrap();
        let entry = WifiTxMetadataEntry::new(head);
        assert!(!entry.control().single());
        assert_eq!(entry.delimiters().deli_num(), 3);
        assert_eq!(usize::from(entry.control().mpdu_len()), MPDU + 4);
    }
}

#[test]
fn a_stuck_detach_gives_nothing_back_and_the_stop_gives_every_frame_with_its_record() {
    brand!(stuck);
    let Bench {
        mut lanes,
        mut device,
        arena,
        mut handles,
    } = bench::<stuck::Key>();
    handles.truncate(3);
    let frames = laid(&lanes, &arena, handles);
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        let _on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first,
                rest: frames,
            },
        );
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        queues.stick(QUEUE);
        let TxAirNow::OnAir(on_air) = device.now() else {
            panic!("on the air")
        };
        let (ended, _) = on_air.ended(mac).ok().expect("ended");
        let Err((MacTxDetachStuck, _ended)) =
            ended.settle(mac, &mut lanes, &arena, |_, record| back.push(record))
        else {
            panic!("stuck")
        };
        assert!(back.is_empty(), "nothing given back");
        assert!(matches!(device.now(), TxAirNow::Ended(..)), "still ended");
    });
    let (_place, idle) = TxQueueDevice::stop(device, &mut lanes, &arena, &reset(), |_, record| {
        back.push(record)
    });
    let TxIdle { .. } = idle;
    assert_eq!(back, [0, 1, 2], "no record lost");
}

#[test]
fn a_stop_gives_back_only_the_chain_on_the_air() {
    brand!(only);
    let Bench {
        mut lanes,
        mut device,
        arena,
        mut handles,
    } = bench::<only::Key>();
    handles.truncate(3);
    let mut frames = laid(&lanes, &arena, handles);
    // The third frame waits with its sender: the device never sees it.
    let waiting = frames.pop().unwrap();
    let (log, memories) = journal();
    on_mac(&log, memories, |mac| {
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        let _on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first,
                rest: frames,
            },
        );
    });
    let mut back = Vec::new();
    let (_place, idle) = TxQueueDevice::stop(device, &mut lanes, &arena, &reset(), |_, record| {
        back.push(record)
    });
    let TxIdle { .. } = idle;
    assert_eq!(back, [0, 1]);
    assert_eq!(waiting.1, 2);
}

#[test]
fn an_abort_that_found_valid_set_gives_every_frame_back() {
    brand!(aborted);
    let Bench {
        mut lanes,
        mut device,
        arena,
        mut handles,
    } = bench::<aborted::Key>();
    handles.truncate(2);
    let frames = laid(&lanes, &arena, handles);
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        let on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first,
                rest: frames,
            },
        );
        let counter = log.time();
        match on_air.abort(
            mac,
            &mut lanes,
            &arena,
            MacTxAbortCause::Forced,
            counter,
            |_, record| back.push(record),
        ) {
            TxAborted::Released(_) => {}
            TxAborted::OnAir(_) | TxAborted::NoEdge(_) => panic!("released"),
        }
        assert!(matches!(device.now(), TxAirNow::Free(_)));
    });
    assert_eq!(back, [0, 1]);
    assert_eq!(queues.is(QUEUE), QueueIs::Idle);
}

#[test]
fn a_release_takes_the_lanes_of_its_own_queue_and_leaves_the_others() {
    brand!(two_queues);
    let Bench {
        mut lanes,
        mut device,
        arena,
        mut handles,
    } = bench::<two_queues::Key>();
    handles.truncate(4);
    let mut frames = laid(&lanes, &arena, handles).into_iter();
    let place: &'static mut MaybeUninit<TxQueueDevice<Queue1, Record>> =
        Box::leak(Box::new(MaybeUninit::uninit()));
    let TxQueues { one, .. } = TxQueues::opened();
    let mut other = TxQueueDevice::build(place, one);
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        // Queue two sends frames 0 and 2, queue one frames 1 and 3: their
        // buffers interleave in the table.
        let (zero, one, two, three) = (
            frames.next().unwrap(),
            frames.next().unwrap(),
            frames.next().unwrap(),
            frames.next().unwrap(),
        );
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first: zero,
                rest: [two].into_iter(),
            },
        );
        assert_eq!(on_air.first(), 0);
        let TxAirNow::Free(free) = other.now() else {
            panic!("free")
        };
        let other_on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first: one,
                rest: [three].into_iter(),
            },
        );
        assert_eq!(other_on_air.first(), 1);
        // The links follow each send's order, across the other's buffer.
        let after = words(&lanes);
        assert_eq!(after[0].2, lanes.addresses[2].address().get());
        assert_eq!(after[1].2, lanes.addresses[3].address().get());
        assert_eq!((after[2].2, after[3].2), (0, 0));
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        let (ended, _) = on_air.ended(mac).ok().expect("ended");
        assert_eq!(ended.first(), 0);
        assert!(
            ended
                .settle(mac, &mut lanes, &arena, |_, record| back.push(record))
                .is_ok()
        );
    });
    assert_eq!(back, [0, 2]);
    assert!(matches!(other.now(), TxAirNow::OnAir(_)));
    let mut rest = Vec::new();
    let (_place, idle) = TxQueueDevice::stop(other, &mut lanes, &arena, &reset(), |_, record| {
        rest.push(record)
    });
    let TxIdle { .. } = idle;
    assert_eq!(rest, [1, 3]);
}

#[test]
fn a_frame_back_is_laid_as_it_was_and_reown_gives_its_descriptor_to_the_hardware_again() {
    brand!(again);
    let Bench {
        mut lanes,
        mut device,
        arena,
        mut handles,
    } = bench::<again::Key>();
    handles.truncate(1);
    let first = laid(&lanes, &arena, handles).pop().unwrap();
    let laid_word = lanes.laid_access().control_word(&first.0);
    assert!(laid_word.tx_owned());
    let (log, memories) = journal();
    let queues = log.answers();
    let mut back = Vec::new();
    on_mac(&log, memories, |mac| {
        let TxAirNow::Free(free) = device.now() else {
            panic!("free")
        };
        let on_air = free.send(
            mac,
            &mut lanes,
            &arena,
            program(),
            TxPublication::default(),
            TxFrames {
                first,
                rest: core::iter::empty(),
            },
        );
        queues.take_on_air(QUEUE);
        queues.end(QUEUE);
        let (ended, _) = on_air.ended(mac).ok().expect("ended");
        assert!(
            ended
                .settle(mac, &mut lanes, &arena, |laid, record| back
                    .push((laid, record)))
                .is_ok()
        );
    });
    let (mut laid, record) = back.pop().unwrap();
    assert_eq!(record, 0);
    // The MPDU's frame control is reached as two bytes at its place.
    let head = lanes.laid_access().mpdu_head::<2, BYTES>(&arena, &mut laid);
    assert_eq!(*head, [0, 0]);
    head[1] = 0x08;
    // The model's MAC leaves the control word as written; a reown sets the
    // owned bit whatever the hardware left.
    lanes.laid_access().reown(&laid);
    assert_eq!(lanes.laid_access().control_word(&laid), laid_word);
    let mut handle = laid.into_handle();
    assert_eq!(arena.bytes_mut(&mut handle)[9], 0x08);
}
