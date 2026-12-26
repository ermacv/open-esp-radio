//! The receive ring over host memory: a model of the walker's registers,
//! the descriptors in a leaked table and the buffers in an arena whose
//! place the test, as the hardware, writes.

extern crate std;

use core::mem::MaybeUninit;
use std::boxed::Box;
use std::collections::VecDeque;
use std::format;
use std::string::String;
use std::vec;
use std::vec::Vec;

use oer_portable_memory_dma::{
    arena::{Arena, ArenaPlace, Brand, Handle, Span},
    placed::SharedPlaced,
};
use oer_portable_memory_placement::{Occupied, OfOneTest};
use oer_portable_time_contracts_settle::SettleCounter;
use oer_portable_time_model::VirtualCounter;
use oer_portable_values_bounded::{Index, Length};

use oer_ip_espressif_wifi_mac_receive_order::{
    Anomaly, Cursor, FrameBytes, LastLost, Offered, Pointer, SingleUnit, Stray, UnitBytes, Walk,
};

use super::{
    Atoms, Chain, FLOOR, FRAME_AT, LastBytes, Reload, RxDescriptors, RxRing, RxRingParts, RxTable,
    Walker, WalkerEnabled, WalkerStart,
};

/// The walker's anomaly as the ring's order reports it.
type RingAnomaly = Anomaly<WifiRxDmaDescriptorControl>;

/// One service with the old view's shape: `f` walks, then the walk ends.
fn serve<B, K, R>(
    ring: &mut RxRing<B, BYTES, RING, ModelWalker>,
    counter: &K,
    f: impl FnOnce(&mut Walk<'_, RING, Atoms<'_, B, BYTES, RING, ModelWalker, K>>) -> R,
) -> Result<R, (RingAnomaly, R)>
where
    B: Brand<Window = Memory>,
    K: SettleCounter + ?Sized,
{
    let mut service = ring.service(counter);
    let mut walk = service.walk();
    let result = f(&mut walk);
    match walk.end() {
        Ok(()) => Ok(result),
        Err(anomaly) => Err((anomaly, result)),
    }
}

/// The place a chain is joined into.
const PLACE: usize = 4 * SIZE;

/// The longest unit the bench's ring is sized for: every descriptor but the
/// tail. The bench's chains may be longer: the
/// relation sizes a ring, it bounds no frame.
const LONGEST: usize = (RING - 2) * SIZE;

/// A single unit's buffer out for `spare`, inside its limits.
fn lend<B, K>(
    unit: SingleUnit<'_, '_, RING, Atoms<'_, B, BYTES, RING, ModelWalker, K>>,
    spare: Handle<B>,
) -> Handle<B>
where
    B: Brand<Window = Memory>,
    K: SettleCounter + ?Sized,
{
    match unit.exchange() {
        Ok(exchange) => exchange.rebind(spare),
        Err((blocked, _)) => panic!("{blocked:?}"),
    }
}
use super::descriptor::{RxDescriptor, rx_landed_word};
use super::walker::{
    CursorWords,
    held::{Held, Key, Operations},
};
use super::words::AddressLow;
use crate::registers::layouts::{WifiRxDmaDescriptor, WifiRxDmaDescriptorControl};
use crate::{AtReset, Mac, Open};
use oer_portable_machine_mmio::{Addresses, At, Instance, hook::Hooked};
use oer_portable_machine_model::{JournalLog, Read, Region, Unmarked};
use oer_portable_memory_dma::{DmaRef, DmaWindow};
use oer_portable_values_address_space::Address;

/// The memory the tests' ring lies in.
pub(crate) struct Memory;

impl DmaWindow for Memory {
    const RANGE: core::ops::Range<u32> = 0x2f00_0000..0x2f08_0000;
}

/// A journal of the MAC's words, each as written.
pub(crate) type Log = JournalLog<fn(&Read) -> u32, Unmarked>;

/// The block's region in the journal.
pub(crate) fn region() -> Region {
    Region::new("WIFI_MAC", Address::new(0x1000), crate::registers::SIZE)
        .expect("the block's region")
}

/// The walker's registers as the ring uses them: what it was told, and the
/// cursor each read reports (the last one again when none is queued); or,
/// once [`Bench::follow_links`] gave it the table, the walker of the stand
/// records, whose cursor is its own ([`Links`]).
#[derive(Default)]
pub(crate) struct ModelWalker {
    links: Option<Links>,
    base: Option<u32>,
    prefix: bool,
    enabled: bool,
    rings: usize,
    cursors: VecDeque<(u32, u32)>,
    cursor: (u32, u32),
    /// The walker never accepts the doorbell.
    stuck: bool,
    /// Doorbells the walker accepts without moving NEXT, before it follows
    /// them again ([`Links`] only).
    inert: usize,
}

/// What a cursor register holds of `address`.
fn low(address: u32) -> AddressLow {
    AddressLow::field::<0>(address)
}

impl Walker<Memory> for ModelWalker {
    type Placement = Placed;
}

impl Held<Memory> for ModelWalker {
    type Operations = Self;
    fn operations(&mut self, Key { _private: () }: Key) -> &mut Self {
        self
    }
}

impl Operations<Memory> for ModelWalker {
    fn cursor(&mut self) -> CursorWords {
        if let Some(cursor) = self.cursors.pop_front() {
            self.cursor = cursor;
        }
        let (last, next) = self.links.as_ref().map_or(self.cursor, Links::cursor);
        CursorWords {
            last: low(last),
            next: low(next),
        }
    }
    fn initialize_prefix(&mut self) {
        self.prefix = true;
    }
    fn write_base(&mut self, head: DmaRef<WifiRxDmaDescriptor<Memory>>) {
        self.base = Some(head.address().get());
        if let Some(links) = &mut self.links
            && links.next.is_none()
        {
            links.next = links.index(head.address().get());
        }
    }
    fn enable(&mut self) {
        self.enabled = true;
        if let (Some(links), Some(base)) = (&mut self.links, self.base) {
            links.next = links.index(base);
        }
    }
    fn disable(&mut self) {
        self.enabled = false;
    }
    fn ring(&mut self) {
        self.rings += 1;
        if self.stuck {
            return;
        }
        if self.inert > 0 {
            self.inert -= 1;
            return;
        }
        if let Some(links) = &mut self.links
            && links.next.is_none()
            && let Some(last) = links.last
        {
            links.next = links.link(last);
        }
    }
    fn reload(&mut self) -> Reload {
        if self.stuck {
            Reload::Pending
        } else {
            Reload::Accepted
        }
    }
    fn fence(&mut self) {}
}

/// The walker of the stand records, over the ring's descriptors: it begins
/// at BASE (`HW_RX_BASE_HEAD_20261122`), goes on at `LAST.next` and reads
/// BASE again only when NEXT is zero; a doorbell with NEXT zero resumes it at
/// `LAST.next`; it stands with NEXT zero at a zero link. A frame no station
/// acknowledges is written into a descriptor whose link is zero; one
/// addressed to the receiver is not written there, nor acknowledged
/// (HW_RX_UNACKNOWLEDGED_TAIL_WRITTEN_20261127,
/// HW_RX_ADDRESSED_TAIL_REFUSED_20261127).
pub(crate) struct Links {
    /// The hardware's own way to the descriptors the ring's table holds.
    descriptors: core::ptr::NonNull<RxDescriptors<Memory, RING>>,
    base: u32,
    last: Option<usize>,
    next: Option<usize>,
    /// What the walker wrote and the ring has not re-armed: a chain's
    /// continuation reads as an armed word (`0x80400100` on the stand), so
    /// the word alone does not tell.
    written: [bool; RING],
}

/// What a frame on the air needs of the receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Air {
    /// A group or management frame: nobody acknowledges it.
    Unacknowledged,
    /// A frame addressed to the receiver, which acknowledges it.
    Addressed,
}

/// What became of a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Landed {
    Written,
    Refused,
}

impl Links {
    /// The descriptors, as the walker reaches them beside the ring's table.
    fn descriptors(&self) -> &RxDescriptors<Memory, RING> {
        #[expect(unsafe_code, reason = "the test is the hardware")]
        // SAFETY: the table's descriptors lie in a static for the test's
        // length; the walker's model reads and writes them only through
        // their volatile words, as the hardware does beside the ring.
        unsafe {
            self.descriptors.as_ref()
        }
    }

    fn address(&self, index: usize) -> u32 {
        self.base + 12 * index as u32
    }
    fn index(&self, address: u32) -> Option<usize> {
        {
            let bytes = u32::try_from(WifiRxDmaDescriptor::<Memory>::SIZE).unwrap();
            (0..RING).find(|index| address == self.base + *index as u32 * bytes)
        }
    }
    fn link(&self, index: usize) -> Option<usize> {
        match RxDescriptor::of(&self.descriptors()[index]).next_address() {
            0 => None,
            address => self.index(address),
        }
    }
    /// Armed for the walker: not written since the ring armed it.
    fn armed(&self, index: usize) -> bool {
        !self.written[index]
    }
    /// The ring re-armed the descriptors from `from` up to `to`, excluded;
    /// the whole ring when it went round (`to == from` with a unit given).
    fn rearmed(&mut self, from: usize, to: usize, given: usize) {
        let count = match (to + RING - from) % RING {
            0 if given > 0 => RING,
            count => count,
        };
        for offset in 0..count {
            self.written[(from + offset) % RING] = false;
        }
    }
    fn cursor(&self) -> (u32, u32) {
        let low = |index: Option<usize>| index.map_or(0, |index| self.address(index));
        (low(self.last), low(self.next))
    }
    /// A frame of `count` descriptors, its last holding `length` bytes.
    fn arrive(&mut self, air: Air, count: usize, length: usize) -> Landed {
        let Some(mut at) = self.next else {
            return Landed::Refused;
        };
        let mut path = Vec::new();
        for position in 0..count {
            if !self.armed(at) || path.contains(&at) {
                return Landed::Refused;
            }
            path.push(at);
            if position + 1 < count {
                match self.link(at) {
                    Some(next) => at = next,
                    None => return Landed::Refused,
                }
            }
        }
        if air == Air::Addressed && path.iter().any(|index| self.link(*index).is_none()) {
            return Landed::Refused;
        }
        for (position, index) in path.iter().enumerate() {
            self.written[*index] = true;
            let terminal = position + 1 == count;
            let bytes = if terminal { length } else { SIZE };
            RxDescriptor::of(&self.descriptors()[*index])
                .write_word0(rx_landed_word(SIZE, bytes, terminal));
        }
        let last = *path.last().unwrap();
        self.last = Some(last);
        self.next = self.link(last);
        Landed::Written
    }
    /// After a service: the walker's way on reaches every armed descriptor,
    /// or it stands at LAST, whose unit the ring withheld.
    fn reaches_every_armed(&self, held: Option<usize>) -> Result<(), String> {
        let armed: Vec<usize> = (0..RING)
            .filter(|index| self.armed(*index) && Some(*index) != held)
            .collect();
        match self.next {
            None => match self.last {
                Some(last) if !self.armed(last) => Ok(()),
                other => Err(format!("NEXT zero, LAST {other:?} re-armed")),
            },
            Some(mut at) => {
                let mut reached = Vec::new();
                for _ in 0..RING {
                    if !self.armed(at) || reached.contains(&at) {
                        break;
                    }
                    reached.push(at);
                    match self.link(at) {
                        Some(next) => at = next,
                        None => break,
                    }
                }
                reached.sort_unstable();
                if reached == armed {
                    Ok(())
                } else {
                    Err(format!("way on {reached:?}, armed {armed:?}"))
                }
            }
        }
    }
}

/// The tests' own placement: a static of the test's image, never published.
macro_rules! test_static {
    (static $name:ident: $ty:ty = zeroed in $section:literal, for $right:ty;) => {
        static $name: oer_portable_memory_dma::placed::DmaStatic<$right, $ty> =
            // SAFETY: the test publishes no address of it to any hardware.
            unsafe { oer_portable_memory_dma::placed::DmaStatic::placed() };
    };
}

/// The table's model address, apart from the arena's.
const TABLE_BASE: u32 = ARENA_BASE + 0x1_0000;

/// Where the host model places the arena, as each placed static.
const ARENA_BASE: u32 = oer_portable_memory_dma::placed::host_base::<Memory>();

const SIZE: usize = 128;
const RING: usize = 4;
const COUNT: usize = 8;
const BYTES: usize = COUNT * SIZE;

/// One test a brand: a brand's place is claimed once.
macro_rules! brand {
    ($name:ident) => {
        #[expect(unsafe_code, reason = "the tests' placement")]
        mod $name {
            oer_portable_memory_placement::own_series! { pub(crate) Series; }
            oer_portable_memory_dma::arena! {
                pub(crate) Rx: window crate::receive::tests::Memory, count 8, size 128, floor 56,
                    placed by test_static in ".dma.bss.receive_test",
                        for oer_portable_memory_placement::Own<Series>;
            }
        }
    };
}

type Ring<B> = RxRing<B, BYTES, RING, ModelWalker>;

impl<B: Brand<Window = Memory>> Ring<B> {
    /// The descriptor `index`, for the test that is its hardware.
    fn descriptor(&self, index: usize) -> RxDescriptor<'_, Memory> {
        RxDescriptor::of(&self.table.descriptors[index])
    }
}

/// The ring over its own brand, built cold, with the spares the arena has
/// beyond the ring, the walker's start and the first byte of the
/// arena's place.
struct Bench<B: Brand<Window = Memory> + 'static> {
    ring: Occupied<'static, Ring<B>>,
    start: Option<WalkerStart<Placed>>,
    spares: Vec<Handle<B>>,
    place: *mut u8,
}

/// The placement of the model walker's MAC.
type Placed = Hooked<'static, Log>;

/// The registers of a MAC of the model walker's placement.
fn mac() -> Mac<Placed> {
    let mut log = Log::new(Read::written);
    let memory = log.block(region(), 0);
    Mac::hooked(Box::leak(Box::new(log)), memory)
}

fn bench<B: Brand<Window = Memory, Place = ArenaPlace<B, BYTES>, Right: OfOneTest>>() -> Bench<B> {
    let (arena, fresh) = Arena::<B, BYTES>::claim(B::Right::right());
    let mut fresh: Vec<_> = fresh.collect();
    let spares = fresh.split_off(RING);
    let ring: [Handle<B>; RING] = fresh.try_into().ok().unwrap();
    let table = Box::leak(Box::new(bytemuck::Zeroable::zeroed()));
    let table = RxTable::new(SharedPlaced::host(table, TABLE_BASE));
    let place: &'static mut MaybeUninit<Ring<B>> = Box::leak(Box::new(MaybeUninit::uninit()));
    let parts = RxRingParts {
        table,
        walker: ModelWalker::default(),
        arena,
        ring,
    };
    let (ring, start) =
        RxRing::publish_cold::<LONGEST>(place, parts, &mut Open::of_modelled(mac()));
    Bench {
        ring,
        start: Some(start),
        spares,
        place: arena.hardware(),
    }
}

impl<B: Brand<Window = Memory> + 'static> Bench<B> {
    /// Descriptor `index`'s DMA address.
    fn descriptor_address(&self, index: usize) -> u32 {
        self.ring.table.base().get() + 12 * index as u32
    }

    /// The walker started, once.
    fn enable(&mut self) -> WalkerEnabled<Placed> {
        let start = self.start.take().unwrap();
        self.ring.enable_walker(start)
    }

    /// The walker completes descriptor `index` with `length` bytes.
    fn complete(&self, index: usize, length: usize, terminal: bool) {
        self.ring
            .descriptor(index)
            .write_word0(rx_landed_word(SIZE, length, terminal));
    }

    /// The walker writes `bytes` from the first byte of arena buffer `buffer`.
    fn write_buffer(&self, buffer: usize, bytes: &[u8]) {
        for (offset, byte) in bytes.iter().enumerate() {
            #[expect(unsafe_code, reason = "the test is the hardware")]
            // SAFETY: inside the place; no slice of these bytes is live.
            unsafe {
                self.place.wrapping_add(buffer * SIZE + offset).write(*byte);
            }
        }
    }

    /// The walker reports LAST at descriptor `last` (or nothing) and NEXT at
    /// descriptor `next` (or zero).
    fn cursor(&mut self, last: Option<usize>, next: Option<usize>) {
        let low = |index: Option<usize>| index.map_or(0, |index| self.descriptor_address(index));
        let cursor = (low(last), low(next));
        self.ring.walker.cursors.push_back(cursor);
    }

    /// The walker from here on is the records' ([`Links`]); before its
    /// start.
    fn follow_links(&mut self) {
        let links = Links {
            descriptors: core::ptr::NonNull::from(&*self.ring.table.descriptors),
            base: self.ring.table.base().get(),
            last: None,
            next: None,
            written: [false; RING],
        };
        self.ring.walker.links = Some(links);
    }

    fn links(&mut self) -> &mut Links {
        self.ring.walker.links.as_mut().unwrap()
    }

    /// The walker's way on reaches every armed descriptor but the one the
    /// order holds.
    fn fenced(&mut self) -> Result<(), String> {
        let held = self.held();
        self.links().reaches_every_armed(held)
    }

    /// The descriptor the order holds: `tail + 1`, when `start` is
    /// `tail + 2`.
    fn held(&self) -> Option<usize> {
        let (start, tail) = (self.ring.list.start(), self.ring.list.tail());
        (start == tail.advance(2)).then(|| tail.advance(1).get())
    }

    fn arm_word(&self) -> WifiRxDmaDescriptorControl {
        RxRing::<B, BYTES, RING, ModelWalker>::ARMED
    }
}

brand!(cold);
#[test]
fn the_cold_publication_arms_and_links_the_ring_and_publishes_its_head_as_base() {
    let bench = bench::<cold::Rx>();
    let ring = &bench.ring;
    for index in 0..RING {
        let descriptor = ring.descriptor(index);
        assert_eq!(
            descriptor.word0(),
            bench.arm_word(),
            "descriptor {index} armed"
        );
        assert_eq!(
            descriptor.buffer_address(),
            ARENA_BASE + (index * SIZE) as u32
        );
        // The walker's list d0 to d(RING − 2), its tail's link zero; the
        // last descriptor armed and linked by none: held.
        let next = if index + 2 < RING {
            bench.descriptor_address(index + 1)
        } else {
            0
        };
        assert_eq!(descriptor.next_address(), next, "descriptor {index}'s link");
    }
    assert_eq!(
        ring.walker.base,
        Some(bench.descriptor_address(0)),
        "BASE = the ring's head: no descriptor outside the rotation"
    );
    assert!(ring.walker.prefix);
    assert!(!ring.walker.enabled, "the walker is started apart");
    assert_eq!(ring.walker.rings, 0);
}

brand!(observed);
#[test]
fn the_descriptor_controls_are_each_word_the_walker_left_in_its_order() {
    let bench = bench::<observed::Rx>();
    bench.complete(0, 60, true);
    bench.complete(3, 84, false);
    let controls = bench.ring.descriptor_controls();
    for (index, control) in controls.iter().enumerate() {
        let expected = match index {
            0 => rx_landed_word(SIZE, 60, true),
            3 => rx_landed_word(SIZE, 84, false),
            _ => bench.arm_word(),
        };
        assert_eq!(*control, expected, "descriptor {index}");
    }
}

brand!(single);
#[test]
fn a_single_unit_is_exchanged_for_a_spare_linked_behind_the_tail_and_rung_once() {
    let mut bench = bench::<single::Rx>();
    let _enabled = bench.enable();
    let frame: Vec<u8> = (0..50).collect();
    bench.write_buffer(0, &[0xaa; 64]);
    let mut unit = vec![0xaa; 64];
    unit.extend_from_slice(&frame);
    bench.write_buffer(0, &unit);
    bench.complete(0, 114, true);
    bench.cursor(Some(0), Some(1));
    let spare = bench.spares.pop().unwrap();
    let clock = VirtualCounter::new(0, 0);
    let lent = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Single(unit)) => {
            assert_eq!(unit.len(), FrameBytes::new(50));
            Some(lend(unit, spare))
        }
        _ => None,
    })
    .ok()
    .unwrap()
    .unwrap();
    let ring = &bench.ring;
    assert_eq!(
        ring.arena.bytes(&lent),
        &frame[..],
        "the frame, behind the header"
    );
    assert_eq!(
        ring.arena.floor(&lent).copy::<FRAME_AT>(),
        [0xaa; 64],
        "its header below"
    );
    let descriptor = ring.descriptor(0);
    assert_eq!(descriptor.word0(), bench.arm_word());
    assert_eq!(
        descriptor.buffer_address(),
        ARENA_BASE + ((COUNT - 1) * SIZE) as u32,
        "the spare"
    );
    assert_eq!(descriptor.next_address(), 0, "held");
    assert_eq!(
        ring.descriptor(RING - 2).next_address(),
        bench.descriptor_address(RING - 1),
        "the held one linked behind the old tail"
    );
    assert_eq!(ring.walker.rings, 1, "one doorbell");
}

brand!(exhausted);
/// An exhausted ring, one unit exchanged, the service
/// returns; the ring rings, and again when the walker settled with NEXT zero
/// and LAST short of the new tail.
#[test]
fn an_exhausted_ring_is_rung_after_one_exchange_and_again_when_next_stayed_zero() {
    let mut bench = bench::<exhausted::Rx>();
    for index in 0..RING - 1 {
        bench.complete(index, 80, true);
    }
    // At the service: the walker's list completed, the walker exhausted.
    // After the first doorbell: NEXT still zero, LAST still the old tail.
    bench.cursor(Some(RING - 2), None);
    bench.cursor(Some(RING - 2), None);
    let spare = bench.spares.pop().unwrap();
    let clock = VirtualCounter::new(0, 0);
    let served = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Single(unit)) => Some(lend(unit, spare)),
        _ => None,
    });
    assert!(served.ok().unwrap().is_some(), "the first unit, of three");
    assert_eq!(bench.ring.walker.rings, 2, "rung, and rung again");
}

brand!(bounded);
#[test]
fn the_view_ends_at_last_and_after_a_dropped_unit() {
    let mut bench = bench::<bounded::Rx>();
    bench.complete(0, 80, true);
    bench.complete(1, 80, true);
    // LAST at 0: descriptor 1 is complete but beyond it.
    bench.cursor(Some(0), Some(1));
    let spare = bench.spares.pop().unwrap();
    let clock = VirtualCounter::new(0, 0);
    let beyond = serve(&mut bench.ring, &clock, |view| {
        let lent = match view.next_unit() {
            Some(Offered::Single(unit)) => Some(lend(unit, spare)),
            _ => None,
        };
        (lent.is_some(), view.next_unit().is_some())
    })
    .ok()
    .unwrap();
    assert_eq!(beyond, (true, false), "the unit at LAST, and none after it");
    // Next service: LAST at 1, the walker on 2; descriptor 2 completed too
    // but beyond LAST. The unit at 1 is dropped.
    bench.complete(2, 80, true);
    bench.cursor(Some(1), Some(2));
    let rung = bench.ring.walker.rings;
    let units = serve(&mut bench.ring, &clock, |view| {
        let mut units = 0;
        while view.next_unit().is_some() {
            units += 1;
        }
        units
    })
    .ok()
    .unwrap();
    assert_eq!(units, 1, "the dropped unit ends the view");
    assert_eq!(
        bench.ring.walker.rings, rung,
        "nothing re-armed, nothing rung"
    );
    assert_eq!(
        bench.ring.list.start().get(),
        1,
        "the dropped unit stays first"
    );
}

brand!(chain);
/// A chain of three buffers, each continuation counting from
/// its first byte; the reader yields exactly the frame, in order, and the
/// buffers are re-armed only after the copy.
#[test]
fn a_chain_is_copied_from_its_unit_s_first_octet_and_re_armed_after() {
    let mut bench = bench::<chain::Rx>();
    let header: Vec<u8> = (0..64).map(|k| (150 + k) as u8).collect();
    let frame: Vec<u8> = (0..SIZE - 64).map(|k| k as u8).collect();
    let first = [header, frame].concat();
    bench.write_buffer(0, &first);
    let second: Vec<u8> = (0..SIZE).map(|k| (100 + k) as u8).collect();
    bench.write_buffer(1, &second);
    let third: Vec<u8> = (0..40).map(|k| (200 + k) as u8).collect();
    bench.write_buffer(2, &third);
    bench.complete(0, SIZE, false);
    bench.complete(1, SIZE, false);
    bench.complete(2, 40, true);
    // The chain ends at the tail, NEXT zero: the held d3 is appended and the
    // doorbell sends the walker to it.
    bench.cursor(Some(2), None);
    bench.cursor(Some(2), Some(3));
    let expected: Vec<u8> = [first, second, third].concat();
    // The hardware's view of the descriptors beside the ring's service.
    let table = core::ptr::NonNull::from(&*bench.ring.table.descriptors);
    #[expect(unsafe_code, reason = "the test is the hardware")]
    // SAFETY: the descriptors lie in a static for the test's length and are
    // read only through their volatile words.
    let table: &RxDescriptors<Memory, RING> = unsafe { table.as_ref() };
    let clock = VirtualCounter::new(0, 0);
    let copied = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Chain(chain)) => {
            // A completed continuation's word reads as an armed one
            // (its length is the capacity, `RX_DONE` clear): the
            // terminal descriptor's shows the unit is completed when
            // offered.
            assert!(
                RxDescriptor::of(&table[2]).word0().rx_done(),
                "completed when offered"
            );
            let length = chain.len();
            let mut out = [0; PLACE];
            let Ok(fit) = chain.fit::<PLACE>() else {
                panic!("a chain fits the place");
            };
            assert_eq!(fit.join(&mut out), length);
            Some(out[..length.get()].to_vec())
        }
        _ => None,
    })
    .ok()
    .unwrap()
    .unwrap();
    assert_eq!(copied, expected, "the header's bytes, then the frame's");
    assert_eq!(copied.len(), SIZE + SIZE + 40);
    for index in 0..3 {
        let descriptor = bench.ring.descriptor(index);
        assert_eq!(descriptor.word0(), bench.arm_word());
        assert_eq!(
            descriptor.buffer_address(),
            ARENA_BASE + (index * SIZE) as u32,
            "in place"
        );
    }
    assert_eq!(
        bench.ring.descriptor(0).next_address(),
        bench.descriptor_address(1)
    );
    assert_eq!(bench.ring.descriptor(1).next_address(), 0, "the new tail");
    assert_eq!(bench.ring.descriptor(2).next_address(), 0, "held");
    assert_eq!(
        bench.ring.descriptor(RING - 1).next_address(),
        bench.descriptor_address(0),
        "the appended one, then the chain behind it"
    );
    // The append's doorbell, then the end's for the chain linked behind.
    assert_eq!(bench.ring.walker.rings, 2);
}

brand!(frames);
/// A chain of two and of three buffers, its last ending below the floor, past
/// it or at the buffer's end, into places of every length up to one past its
/// own: the first octets of the unit, its header's before the frame's, as many
/// as fit, and the count; the place's rest untouched.
#[test]
fn a_chain_is_copied_as_far_as_the_place_reaches_and_counted() {
    let bench = bench::<frames::Rx>();
    let floor = frames::Rx::FLOOR;
    // No two octets of the chain's reach are at the same value 251 apart.
    let written = |buffer: usize| (0..SIZE).map(move |at| ((buffer * SIZE + at) % 251) as u8);
    // The run crosses the ring's end: its second buffer is the ring's first.
    let first = Index::<RING>::new(RING - 1).unwrap();
    for buffer in 0..3 {
        let at = first.advance(buffer).get();
        bench.write_buffer(at, &written(buffer).collect::<Vec<_>>());
    }
    let span = |len| Span::new(floor, len).unwrap();
    let chains = [2, 3].into_iter().flat_map(|count| {
        let before = (count - 1) * SIZE;
        [
            (
                count,
                LastBytes::Floor(Length::constant::<24>(), span(0)),
                before + 24,
            ),
            (
                count,
                LastBytes::Floor(Length::constant::<FLOOR>(), span(0)),
                before + floor,
            ),
            (count, LastBytes::Beyond(span(10)), before + floor + 10),
            (count, LastBytes::Beyond(Span::FULL), before + SIZE),
        ]
    });
    for (count, last, length) in chains {
        let chain = Chain {
            arena: &bench.ring.arena,
            lents: &bench.ring.slots,
            first,
            count,
            last,
        };
        assert_eq!((count - 1) * SIZE + last.len(), length);
        let expected: Vec<u8> = (0..count).flat_map(written).take(length).collect();
        // Miri follows every octet, at some thousand times the cost: it takes
        // a few of the shorter rooms, and both sides of the frame's end.
        let every = if cfg!(miri) { 61 } else { 1 };
        for room in (0..length).step_by(every).chain([length, length + 1]) {
            let fits = room.min(length);
            let mut out = vec![0xff; room];
            assert_eq!(
                chain.copy_to(&mut out).get(),
                fits,
                "{count} buffers, {room}"
            );
            assert_eq!(out[..fits], expected[..fits], "{count} buffers, {room}");
            assert!(out[fits..].iter().all(|octet| *octet == 0xff));
        }
    }
}

/// What a served view handed the keeper, or the anomaly with it.
type Served<B> = Result<Option<Handle<B>>, (RingAnomaly, Option<Handle<B>>)>;

/// Serve one view in which the keeper lends the first single unit, or
/// copies nothing: what it was handed.
fn lend_first<B: Brand<Window = Memory> + 'static>(
    bench: &mut Bench<B>,
    clock: &impl SettleCounter,
) -> Served<B> {
    let spare = bench.spares.pop().unwrap();
    serve(&mut bench.ring, clock, |view| match view.next_unit() {
        Some(Offered::Single(unit)) => Some(lend(unit, spare)),
        _ => None,
    })
}

brand!(long);
#[test]
fn a_length_past_the_buffer_or_inside_the_header_stops_the_view_as_an_anomaly() {
    let mut bench = bench::<long::Rx>();
    for (length, case) in [
        (SIZE + 4, "past the buffer"),
        (30, "below the floor"),
        (FRAME_AT - 4, "inside the header, above the floor"),
    ] {
        bench.complete(0, length, true);
        bench.cursor(Some(0), Some(1));
        let word = bench.ring.descriptor(0).word0();
        let clock = VirtualCounter::new(0, 0);
        let served = lend_first(&mut bench, &clock);
        assert!(
            matches!(served, Err((RingAnomaly::Length { word: seen }, None)) if seen == word),
            "{case}: the anomaly, no unit"
        );
        assert_eq!(bench.ring.walker.rings, 0, "{case}: nothing re-armed");
        assert_eq!(
            bench.ring.descriptor(0).word0(),
            word,
            "{case}: the descriptor as the walker left it"
        );
        assert_eq!(bench.ring.list.start().get(), 0, "{case}");
    }
}

brand!(continuation);
#[test]
fn a_chain_s_continuation_length_field_is_not_read() {
    let mut bench = bench::<continuation::Rx>();
    bench.complete(0, 100, false);
    bench.complete(1, 40, true);
    bench.cursor(Some(1), Some(2));
    let clock = VirtualCounter::new(0, 0);
    let served = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Chain(chain)) => {
            let length = chain.len();
            let Ok(fit) = chain.fit::<PLACE>() else {
                panic!("a chain fits the place");
            };
            assert_eq!(fit.join(&mut [0; PLACE]), length);
            Some(length)
        }
        _ => None,
    });
    assert!(
        matches!(served, Ok(Some(len)) if len == UnitBytes::new(SIZE + 40)),
        "the continuation's bytes are SIZE whatever its field holds"
    );
    assert_eq!(bench.ring.walker.rings, 1);
    assert_eq!(bench.ring.list.start().get(), 2);
}

brand!(stuck);
#[test]
fn a_doorbell_the_walker_does_not_accept_is_an_anomaly_with_the_unit_lent() {
    let mut bench = bench::<stuck::Rx>();
    bench.complete(0, 80, true);
    bench.cursor(Some(0), Some(1));
    bench.ring.walker.stuck = true;
    // A counter that moves 5 cycles at every sample: a settle on it ends.
    let clock = VirtualCounter::new(0, 5);
    let served = lend_first(&mut bench, &clock);
    assert!(
        matches!(served, Err((RingAnomaly::DoorbellPending, Some(_)))),
        "the anomaly, the unit with it"
    );
    assert_eq!(bench.ring.walker.rings, 1, "rung once, never accepted");
    assert_eq!(
        bench.ring.descriptor(RING - 2).next_address(),
        bench.descriptor_address(RING - 1),
        "the held one linked"
    );
}

brand!(turn);
#[test]
fn a_stopped_ring_s_release_gives_every_buffer_back_and_publishes_again() {
    let mut bench = bench::<turn::Rx>();
    assert!(bench.ring.walker.prefix, "the prefix before the first BASE");
    let enabled = bench.enable();
    assert!(bench.ring.walker.enabled);
    // One exchange: descriptor 0 now holds the last spare, buffer 7.
    bench.complete(0, 80, true);
    bench.cursor(Some(0), Some(1));
    let spare = bench.spares.pop().unwrap();
    let clock = VirtualCounter::new(0, 0);
    let _lent = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Single(unit)) => Some(lend(unit, spare)),
        _ => None,
    })
    .ok()
    .flatten()
    .unwrap();
    let edge = bench.ring.stop_walker(enabled);
    assert!(!bench.ring.walker.enabled, "the walker's edge");
    let super::WalkerEdge { .. } = edge;
    let Bench {
        mut ring, spares, ..
    } = bench;
    // The block's reset sets the enable again.
    ring.walker.enabled = true;
    let (parts, place) = RxRing::release(ring, &AtReset::of_modelled(mac()));
    assert!(!parts.walker.enabled, "off before a buffer is anyone's");
    assert_eq!(
        parts
            .ring
            .iter()
            .map(|handle| handle.span().len())
            .collect::<Vec<_>>(),
        [SIZE - FLOOR; RING],
        "every handle the whole buffer above the floor"
    );
    assert_eq!(
        spares.len() + 1 + RING,
        COUNT,
        "the lent unit is out, every other buffer back"
    );
    let (again, _start) =
        RxRing::publish_cold::<LONGEST>(place, parts, &mut Open::of_modelled(mac()));
    let buffers: Vec<u32> = again
        .table
        .descriptors
        .iter()
        .map(|layout| layout.buffer().read().address())
        .collect();
    assert_eq!(
        buffers,
        [7, 1, 2, 3].map(|buffer| ARENA_BASE + (buffer * SIZE) as u32),
        "the second publication arms the buffers the release gave back"
    );
    assert_eq!(again.list.start().get(), 0, "a cold start from the head");
    assert!(!again.walker.enabled, "the walker is started apart");
}

brand!(standing);
#[test]
fn the_standing_names_the_cursor_and_the_tail_as_read() {
    let mut bench = bench::<standing::Rx>();
    bench.cursor(Some(2), None);
    bench.cursor(Some(2), None);
    let seen = bench.ring.standing();
    let at = |index| Pointer::At(Index::<RING>::new(index).unwrap());
    let cursor = |last, next| Cursor { last, next };
    assert_eq!(seen.cursor, cursor(at(2), Pointer::Zero));
    assert_eq!(seen.tail.get(), RING - 2);
    assert!(!seen.tail_done && seen.cursor == seen.again);
    bench.cursor(Some(2), Some(RING - 1));
    bench.cursor(Some(3), Some(RING - 1));
    let moving = bench.ring.standing();
    assert_eq!(moving.cursor, cursor(at(2), at(RING - 1)));
    assert_ne!(
        moving.cursor, moving.again,
        "the cursor moved between the reads"
    );
}

brand!(standing_completed);
#[test]
fn the_standing_names_a_completed_tail_with_next_zero() {
    // The second recorded state of a stall: the walker wrote the tail and
    // stopped there, NEXT zero.
    let mut bench = bench::<standing_completed::Rx>();
    bench.complete(RING - 2, 40, true);
    bench.cursor(Some(RING - 2), None);
    bench.cursor(Some(RING - 2), None);
    let seen = bench.ring.standing();
    let stands = Cursor {
        last: Pointer::At(Index::new(RING - 2).unwrap()),
        next: Pointer::Zero,
    };
    assert_eq!(seen.cursor, stands);
    assert_eq!(seen.tail.get(), RING - 2);
    assert!(seen.tail_done, "the tail's word reads RX_DONE");
    assert_eq!(seen.cursor, seen.again);
}

brand!(foreign_last);
/// A cursor word past the ring's end and one between two of its descriptors,
/// each told apart from the zero of a walker that has completed nothing, with
/// the word as it was read.
#[test]
fn a_cursor_word_that_names_no_descriptor_is_the_ring_s_anomaly() {
    let clock = VirtualCounter::new(0, 0);
    let mut bench = bench::<foreign_last::Rx>();
    bench.cursor(None, Some(0));
    assert_eq!(
        serve(&mut bench.ring, &clock, |view| view.next_unit().is_none()),
        Ok(true)
    );
    let past = bench.descriptor_address(RING);
    let between = bench.descriptor_address(1) + 4;
    let next = bench.descriptor_address(1);
    for foreign in [past, between] {
        let stray = Stray::new(low(foreign).get());
        for (cursor, anomaly) in [
            (
                (foreign, next),
                RingAnomaly::Last(LastLost::Elsewhere(stray)),
            ),
            ((0, foreign), RingAnomaly::Next(stray)),
        ] {
            let order = bench.ring.list;
            bench.ring.walker.cursors.push_back(cursor);
            let served = serve(&mut bench.ring, &clock, |view| view.next_unit().is_none());
            assert_eq!(served, Err((anomaly, true)));
            // The order as it was: each run begins at the same publication.
            bench.ring.list = order;
        }
    }
}

brand!(continuation_words);
#[test]
fn a_chain_shows_its_continuations_words_as_the_walker_left_them() {
    let mut bench = bench::<continuation_words::Rx>();
    bench.complete(0, 200, false);
    bench.complete(1, 128, false);
    bench.complete(2, 40, true);
    bench.cursor(Some(2), None);
    bench.cursor(Some(2), Some(3));
    let first = bench.ring.descriptor(0).word0();
    let middle = bench.ring.descriptor(1).word0();
    let clock = VirtualCounter::new(0, 0);
    let seen = serve(&mut bench.ring, &clock, |view| match view.next_unit() {
        Some(Offered::Chain(chain)) => {
            let words: Vec<_> = chain.continuations().collect();
            let count = chain.count();
            let Ok(fit) = chain.fit::<PLACE>() else {
                panic!("a chain fits the place");
            };
            fit.join(&mut [0; PLACE]);
            Some((words, count))
        }
        _ => None,
    })
    .ok()
    .flatten()
    .unwrap();
    assert_eq!(seen, (vec![first, middle], 3));
}

/// Serve the ring, copying every unit in place up to `take` units (all with
/// `None`), the next one dropped: the units given.
fn serve_copying<B: Brand<Window = Memory> + 'static>(
    bench: &mut Bench<B>,
    take: Option<usize>,
) -> usize {
    match serve_copying_or_anomaly(bench, take) {
        Ok(given) => given,
        Err((anomaly, _)) => panic!("{anomaly:?}"),
    }
}

/// As [`serve_copying`], the anomaly with the units given. The counter moves
/// 5 cycles at every sample, so a settle that never holds ends.
fn serve_copying_or_anomaly<B: Brand<Window = Memory> + 'static>(
    bench: &mut Bench<B>,
    take: Option<usize>,
) -> Result<usize, (RingAnomaly, usize)> {
    let clock = VirtualCounter::new(0, 5);
    let from = bench.ring.list.start().get();
    let spares = &mut bench.spares;
    let served = serve(&mut bench.ring, &clock, |view| {
        let mut given = 0;
        while let Some(unit) = view.next_unit() {
            if take == Some(given) {
                break;
            }
            match unit {
                // Its buffer out for a spare, and back among the spares.
                Offered::Single(single) => {
                    let spare = spares.pop().unwrap();
                    spares.push(lend(single, spare));
                }
                Offered::Chain(chain) => {
                    let Ok(fit) = chain.fit::<PLACE>() else {
                        panic!("a chain fits the place");
                    };
                    fit.join(&mut [0_u8; PLACE]);
                }
            }
            given += 1;
        }
        given
    });
    let to = bench.ring.list.start().get();
    let given = match served {
        Ok(given) | Err((_, given)) => given,
    };
    if let Some(links) = bench.ring.walker.links.as_mut() {
        links.rearmed(from, to, given);
    }
    served
}

brand!(written_whole);
/// The walker wrote every descriptor, the tail too,
/// before the first service. One service gives every unit, LAST's last,
/// once the walker has left it; the walker goes on.
#[test]
fn a_ring_written_whole_is_given_whole_in_one_service_and_goes_on() {
    let mut bench = bench::<written_whole::Rx>();
    bench.follow_links();
    let _enabled = bench.enable();
    for _ in 0..RING - 1 {
        assert_eq!(
            bench.links().arrive(Air::Unacknowledged, 1, 80),
            Landed::Written
        );
    }
    assert_eq!(
        bench.links().arrive(Air::Unacknowledged, 1, 80),
        Landed::Refused,
        "the held descriptor is not written"
    );
    assert_eq!(
        (bench.links().last, bench.links().next),
        (Some(RING - 2), None),
        "the tail written, nowhere to go on"
    );
    assert_eq!(serve_copying(&mut bench, None), RING - 1, "every unit");
    assert_eq!(
        bench.links().next,
        Some(RING - 1),
        "the walker goes on at the appended one"
    );
    assert_eq!(bench.fenced(), Ok(()));
    assert_eq!(
        bench.links().arrive(Air::Unacknowledged, 1, 80),
        Landed::Written,
        "the next frame lands"
    );
    assert_eq!(serve_copying(&mut bench, None), 1);
}

brand!(whole_list);
/// One frame nobody acknowledges over the walker's whole list, its last the
/// tail: the walker stands with NEXT zero. The order appends the held
/// descriptor and rings; the walker goes on to it, the chain is given and
/// its descriptors go back, and the next frame lands where the walker went.
/// BASE is written once, at the publication.
#[test]
fn the_whole_list_chain_is_given_after_the_held_descriptor_is_appended() {
    let mut bench = bench::<whole_list::Rx>();
    bench.follow_links();
    let _enabled = bench.enable();
    assert_eq!(
        bench.links().arrive(Air::Unacknowledged, RING - 1, 40),
        Landed::Written
    );
    assert_eq!(
        (bench.links().last, bench.links().next),
        (Some(RING - 2), None)
    );
    let base = bench.ring.walker.base;
    assert_eq!(serve_copying(&mut bench, None), 1, "the one chain");
    assert_eq!(bench.ring.walker.base, base, "BASE not written again");
    assert_eq!(
        bench.links().next,
        Some(RING - 1),
        "the walker at the appended one"
    );
    assert_eq!(bench.fenced(), Ok(()));
    assert_eq!(
        bench.links().arrive(Air::Addressed, 1, 80),
        Landed::Written,
        "the next frame lands"
    );
    assert_eq!(bench.links().last, Some(RING - 1));
    assert_eq!(serve_copying(&mut bench, None), 1);
    assert_eq!(bench.fenced(), Ok(()));
}

brand!(addressed_tail);
/// An addressed frame is not written into the descriptor whose link is
/// zero: the walker stops before the tail, and the ring goes on.
#[test]
fn addressed_frames_stop_before_the_tail_and_the_ring_goes_on() {
    let mut bench = bench::<addressed_tail::Rx>();
    bench.follow_links();
    let _enabled = bench.enable();
    let landed: Vec<Landed> = (0..RING)
        .map(|_| bench.links().arrive(Air::Addressed, 1, 80))
        .collect();
    assert_eq!(
        landed.iter().filter(|l| **l == Landed::Written).count(),
        RING - 2
    );
    assert_eq!(serve_copying(&mut bench, None), RING - 2);
    assert_eq!(bench.fenced(), Ok(()));
}

brand!(every_order);
/// In every order of arrivals (both kinds, singles and chains of two) and
/// services (all units, or some and then one dropped): after each service
/// the walker's way on reaches every armed descriptor, or it stands at LAST,
/// whose unit is withheld; and every service but those ends with the walker
/// able to go on.
#[test]
fn after_every_service_the_walker_s_way_on_reaches_every_armed_descriptor() {
    let mut bench = bench::<every_order::Rx>();
    bench.follow_links();
    let _enabled = bench.enable();
    // A fixed linear congruential sequence: the same orders every run.
    let mut seed: u32 = 0x444;
    let mut draw = |bound: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % bound
    };
    let mut services = 0;
    let steps = if cfg!(miri) { 500 } else { 20_000 };
    for step in 0..steps {
        match draw(6) {
            0..=3 => {
                let air = if draw(2) == 0 {
                    Air::Unacknowledged
                } else {
                    Air::Addressed
                };
                let count = 1 + draw(2) as usize;
                let _ = bench.links().arrive(air, count, 80);
            }
            _ => {
                let take = match draw(3) {
                    0 => None,
                    taken => Some(taken as usize - 1),
                };
                serve_copying(&mut bench, take);
                services += 1;
                if let Err(found) = bench.fenced() {
                    panic!("step {step}, take {take:?}: {found}");
                }
            }
        }
    }
    assert!(services > steps / 4);
}

/// A ring written whole, its tail too, by frames nobody acknowledges.
fn written_whole<B: Brand<Window = Memory> + 'static>(bench: &mut Bench<B>) {
    bench.follow_links();
    let _enabled = bench.enable();
    for _ in 0..RING - 1 {
        assert_eq!(
            bench.links().arrive(Air::Unacknowledged, 1, 80),
            Landed::Written
        );
    }
}

brand!(inert_doorbell);
/// The view's doorbell accepted, NEXT left zero: LAST's unit is not given in
/// that service. The next service reads NEXT zero again, rings, gives the
/// unit once NEXT has left zero, and the ring goes on.
#[test]
fn a_doorbell_that_leaves_next_zero_withholds_last_until_a_service_reads_it_off_zero() {
    let mut bench = bench::<inert_doorbell::Rx>();
    written_whole(&mut bench);
    bench.ring.walker.inert = 1;
    assert_eq!(serve_copying(&mut bench, None), RING - 2, "LAST withheld");
    assert_eq!(bench.links().next, None);
    assert!(!bench.links().armed(RING - 2), "LAST not re-armed");
    assert_eq!(serve_copying(&mut bench, None), 1, "LAST's unit, given");
    assert_eq!(bench.fenced(), Ok(()));
    assert_ne!(bench.links().next, None, "the walker goes on");
    assert_eq!(
        bench.links().arrive(Air::Unacknowledged, 1, 80),
        Landed::Written
    );
    assert_eq!(serve_copying(&mut bench, None), 1);
}

brand!(pending_last);
/// The tail written and the walker never accepts the view's doorbell: the
/// view stops at the anomaly, and LAST's unit is not given.
#[test]
fn a_view_s_doorbell_never_accepted_stops_at_the_anomaly_with_last_withheld() {
    let mut bench = bench::<pending_last::Rx>();
    written_whole(&mut bench);
    bench.ring.walker.stuck = true;
    let served = serve_copying_or_anomaly(&mut bench, None);
    assert_eq!(served, Err((RingAnomaly::DoorbellPending, RING - 2)));
    assert!(!bench.links().armed(RING - 2), "LAST not re-armed");
}

/// An instance whose registers no test touches: the ring as an image has it.
struct Placeless;

impl Instance for Placeless {
    const BASE: usize = 0x2010_4000;
}

impl Addresses for Placeless {
    type Memory = Memory;
}

/// The ring's parts, the ring and its place cross to another task by their
/// type: the table holds its descriptors exclusively.
#[test]
fn the_ring_s_parts_the_ring_and_its_place_are_send() {
    fn send<T: Send>() {}
    type Walker = super::ReceiveWalker<At<Placeless>>;
    send::<RxTable<Memory, RING>>();
    send::<super::RxRingParts<cold::Rx, BYTES, RING, Walker>>();
    send::<RxRing<cold::Rx, BYTES, RING, Walker>>();
    send::<Occupied<'static, RxRing<cold::Rx, BYTES, RING, Walker>>>();
    send::<&'static mut MaybeUninit<RxRing<cold::Rx, BYTES, RING, Walker>>>();
}

/// The hardware may still write a ring's buffers as its handle is let go: that
/// drops the ring, and so must give no memory away. Its release alone does.
#[test]
fn a_ring_let_go_gives_no_memory_away() {
    type Walker = super::ReceiveWalker<At<Placeless>>;
    assert!(!core::mem::needs_drop::<
        RxRing<cold::Rx, BYTES, RING, Walker>,
    >());
}
