//! The staging places under the contract's own round, over an arena and the port's queues. The
//! headers that the hardware writes below a buffer's floor are told by the test.

use std::boxed::Box;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::vec::Vec;

use oer_portable_memory_dma::arena::ArenaPlace;
use oer_portable_memory_hand_over::{AffineSpscQueue, AffineSpscSender};
use oer_portable_memory_placement::OfOneTest;
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::{
    EthernetAddresses, Lendable, OutsideTheUnit, PortBase, ReceivePort, RingUnits, Round,
    UnitHandle, data::Sealed,
};
use oer_protocols_ieee80211_testing_model::{ModelCaps, StationModel};
use oer_soc_espressif_family_radio_ieee80211_receive_keeper::UnitBytes;

use super::*;

const SIZE: usize = 128;
const RING: usize = 2;
const STAGING: usize = 2;
/// The ring's, one a staging place and one in reserve.
const COUNT: usize = 5;
const BYTES: usize = COUNT * SIZE;
/// A long place: its header and a frame of 128 octets.
const LONG: usize = HEADER + 128;
const DOWN: usize = 4;

const OURS: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];
const OTHER: [u8; 6] = [2, 0, 0, 0, 0, 3];

type Ends<B> = PortEnds<HandleSet<B>, LONG, DOWN, 1>;
type DownEnd<B> = AffineSpscSender<'static, Down<'static, Handle<B>, LONG>, DOWN>;

/// A brand of its own and its home, for one test: a brand's right comes once.
macro_rules! home {
    ($brand:ident, $home:ident, $series:ident, $block:literal) => {
        oer_portable_memory_placement::own_series! { $series; }
        oer_portable_memory_dma::arena! {
            $brand: window oer_soc_espressif_esp32s31_hal::layouts::DmaWindow, count 5, size 128, floor 56,
                placed by oer_soc_espressif_esp32s31_hal::dma_static in block $block,
                for oer_portable_memory_placement::Own<$series>;
        }

        struct $home;

        impl Home for $home {
            type Brand = $brand;
            const SET: &'static HandleSet<$brand> = {
                static SET: HandleSet<$brand> = HandleSet::new();
                &SET
            };
            fn came() {}
        }
    };
}

/// Frames to us alone are asked for; a key was changed when `earlier` says so.
#[derive(Default)]
struct Rules {
    earlier: Cell<bool>,
}

impl Reception for Rules {
    fn asks(&self, head: &RxHead) -> Asked {
        match head.header() {
            Some(header) if header.receiver != Eui48::new(OURS) => Asked::ByNone,
            _ => Asked::For,
        }
    }
    fn verified(&self, _: &RxHeader) -> RxCryptoStatus {
        if self.earlier.get() {
            RxCryptoStatus::VerifiedUnderAnEarlierKey
        } else {
            RxCryptoStatus::DecryptedAndIntegrityVerified
        }
    }
    fn channel(&self) -> Channel {
        Channel::ghz2_4(13, ChannelWidth::Mhz20).unwrap()
    }
}

/// A port of the receive side alone.
struct Bench<H: Home> {
    staging: Staging<H, LONG, STAGING>,
    arena: Arena<H::Brand, BYTES>,
    ends: Ends<H::Brand>,
    down: DownEnd<H::Brand>,
    /// The headers that the hardware wrote, by the number their frame carries.
    headers: RefCell<HashMap<u8, [u8; HEADER]>>,
    rules: Rules,
    /// What went up since the last look.
    up: Vec<Up>,
    next: u8,
}

impl<H: Home> PortBase<'_> for Bench<H> {
    type Caps = ModelCaps;
    type Layout = StationModel;
}

impl<H: Home> ReceivePort<'_> for Bench<H> {
    type Meta = RxMeta;
    type Held = Held<H>;
    type Lent = Loan<H, BYTES>;
    const STAGING: usize = STAGING;
    const RING: RingUnits = RingUnits::constant::<{ (RING + DOWN) as u8 }>();

    fn round_open(&mut self, _: &Sealed, _: Instant) -> usize {
        self.staging.open(self.ends.spares)
    }
    fn round_service(&mut self, _: &Sealed) -> StagedPlaces {
        let Self {
            staging,
            arena,
            ends,
            headers,
            rules,
            ..
        } = self;
        let (staged, up) = staging.stage_by(arena, ends, rules, |buffer| {
            headers.borrow()[&arena.bytes(buffer)[NUMBER]]
        });
        self.up.push(up);
        staged
    }
    fn round_take(&mut self, _: &Sealed, place: Index<PLACES>) -> Option<Taken<Held<H>>> {
        self.staging.take(&self.arena, place)
    }
    fn round_unit(&self, _: &Sealed, place: Index<PLACES>) -> &Staged<RxMeta> {
        self.staging.unit(place)
    }
    fn round_held<'s>(&'s self, _: &Sealed, held: &'s Held<H>) -> &'s [u8] {
        self.arena.held_bytes(held)
    }
    fn round_held_mut<'s>(&'s mut self, _: &Sealed, held: &'s mut Held<H>) -> &'s mut [u8] {
        self.arena.held_bytes_mut(held)
    }
    fn round_joined(&self, _: &Sealed, place: Index<PLACES>) -> &[u8] {
        self.staging.joined(place)
    }
    fn round_joined_mut(&mut self, _: &Sealed, place: Index<PLACES>) -> &mut [u8] {
        self.staging.joined_mut(place)
    }
    fn round_lend(&mut self, _: &Sealed, place: Index<PLACES>, held: Held<H>) -> Self::Lent {
        self.staging.lend(&self.arena, place, held)
    }
    fn round_close(&mut self, _: &Sealed, back: PlaceSet) -> Rest {
        let (rest, up) = self.staging.close(&self.ends, back);
        self.up.push(up);
        rest
    }
}

/// Where a test's frame carries its number: the low octet of its Sequence Control.
const NUMBER: usize = 22;

/// A Data frame to `to` whose Frame Control's second octet is `flags`, with `body` octets behind
/// its header.
fn data(to: [u8; 6], flags: u8, number: u8, body: usize) -> Vec<u8> {
    let mut frame = std::vec![0x08, flags, 0, 0];
    frame.extend(to);
    frame.extend(PEER);
    frame.extend(PEER);
    frame.extend([number, 0]);
    frame.extend((0..body).map(|at| at as u8));
    frame
}

const FROM_DS: u8 = 0x02;
const PROTECTED: u8 = 0x40;

/// The header of a frame of `octets` that lies in the buffer, `cut` more on the air.
fn header(octets: usize, cut: usize, state: u8) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    let [s0, s1] = ((octets + cut + 4) as u16).to_le_bytes();
    let [d0, d1] = ((octets + 8) as u16).to_le_bytes();
    *header.last_chunk_mut().unwrap() = [s0, s1, d0, d1, state, 0, 0, 0];
    header
}

impl<H: Home> Bench<H>
where
    H::Brand: Brand<Place = ArenaPlace<H::Brand, BYTES>, Right: OfOneTest>,
{
    /// The arena's buffers beyond the ring's at rest.
    fn new() -> (Self, Vec<Handle<H::Brand>>) {
        let (arena, mut fresh) = Arena::claim(<H::Brand as Brand>::Right::right());
        let ring = fresh.by_ref().take(RING).collect();
        let spares: &'static HandleSet<H::Brand> = Box::leak(Box::default());
        fresh.for_each(|handle| spares.put(handle));
        let (down_tx, down) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        let (places, _) = Box::leak(Box::new(AffineSpscQueue::new())).split();
        let bench = Self {
            staging: Staging::new(),
            arena,
            ends: PortEnds {
                down,
                spares,
                places,
            },
            down: down_tx,
            headers: RefCell::default(),
            rules: Rules::default(),
            up: Vec::new(),
            next: 0,
        };
        (bench, ring)
    }

    /// The ring's service sends `frame` down in `buffer`, `header` before it, as the keeper does.
    fn lands(&self, mut buffer: Handle<H::Brand>, frame: &[u8], header: [u8; HEADER]) {
        self.arena.bytes_mut(&mut buffer)[..frame.len()].copy_from_slice(frame);
        self.headers.borrow_mut().insert(frame[NUMBER], header);
        let len = FrameBytes::new(frame.len().next_multiple_of(4));
        assert!(self.down.try_send(Down::Rebound { buffer, len }).is_ok());
    }

    fn joined(&self, place: Place<'static, LONG>, frame: &[u8], header: [u8; HEADER]) {
        place[..HEADER].copy_from_slice(&header);
        place[HEADER..HEADER + frame.len()].copy_from_slice(frame);
        let len = UnitBytes::new(HEADER + frame.len().next_multiple_of(4));
        assert!(self.down.try_send(Down::Joined { place, len }).is_ok());
    }

    fn open(&mut self) -> Round<'_, '_, Self> {
        self.up.clear();
        Round::open(self, Instant::EPOCH)
    }
}

/// A unit that lies in its buffer.
fn lendable<H: Home>(unit: UnitHandle<'_, Held<H>>) -> Lendable<'_, Held<H>> {
    match unit {
        UnitHandle::Lendable(unit) => unit,
        UnitHandle::Joined(_) => panic!("the unit is joined"),
    }
}

home!(Whole, WholeHome, WholeSeries, "staged_test_whole");

#[test]
fn a_unit_has_its_exact_bytes_and_a_loan_of_it_frees_a_place_as_it_comes_home() {
    let (mut bench, mut ring) = Bench::<WholeHome>::new();
    // 27 octets, of which the ring says 28.
    let frame = data(OURS, FROM_DS, 1, 3);
    bench.lands(ring.pop().unwrap(), &frame, header(27, 0, 0));
    bench.lands(
        ring.pop().unwrap(),
        &data(OURS, FROM_DS, 2, 8),
        header(32, 0, 0),
    );
    bench.lands(
        bench.ends.spares.pick().unwrap(),
        &data(OURS, FROM_DS, 3, 8),
        header(32, 0, 0),
    );

    let mut round = bench.open();
    let first = round.staged().unwrap();
    let read = round.unit(&first);
    assert_eq!(read.bytes, frame);
    let common = *read.meta;
    assert_eq!(
        common.crypto,
        RxEvidence::HardwareObserved(RxCryptoStatus::Unprotected)
    );
    assert_eq!(common.channel.number(), 13);
    let mut lent = round.lend(lendable(first));
    let second = round.staged().unwrap();
    assert_eq!(round.unit(&second).bytes[NUMBER], 2);
    // Two places, two units: the third waits down.
    assert!(round.staged().is_none());
    round.release(second);
    // A place is free again and a unit is down.
    assert_eq!(round.close(), Rest::Round);
    assert_eq!(bench.up, [Up::Nothing, Up::Something]);
    assert_eq!(bench.ends.spares.resting(), 3);

    lent.bytes_mut()[26] = 7;
    assert_eq!(lent.bytes()[..26], frame[..26]);
    // The lent place stays taken: one is left for the third, and nothing came home.
    let mut round = bench.open();
    assert_eq!(round.reclaimed(), 0);
    let third = round.staged().unwrap();
    assert_eq!(round.unit(&third).bytes[NUMBER], 3);
    round.release(third);
    assert_eq!(round.close(), Rest::Signal);

    drop(lent);
    assert_eq!(WholeHome::SET.resting(), 1);
    let mut round = bench.open();
    assert_eq!(round.reclaimed(), 1);
    assert!(round.staged().is_none());
    assert_eq!(round.close(), Rest::Signal);
    // Every buffer rests, and every place is free.
    assert_eq!(
        (WholeHome::SET.resting(), bench.ends.spares.resting()),
        (0, COUNT)
    );
    assert_eq!(bench.staging.returned(), Returned::default());
}

home!(Back, BackHome, BackSeries, "staged_test_back");

#[test]
fn what_the_port_cannot_give_goes_back_at_once_and_is_counted_by_its_reason() {
    let (mut bench, ring) = Bench::<BackHome>::new();
    drop(ring);
    let resting = bench.ends.spares.resting();
    let good = header(32, 0, 0);
    let mut optional = good;
    // One of the header's octets is the first of the channel information's length.
    let at = (0..HEADER - 8)
        .find(|&at| {
            let mut header = good;
            header[at] = 1;
            received::frame(&header, FrameBytes::new(32)) == Err(Unvouched::Optional)
        })
        .unwrap();
    optional[at] = 1;
    let mut unread = data(OURS, FROM_DS, 5, 8);
    // Protocol version 1, which no reader has.
    unread[0] |= 1;
    let expected = |returned: &mut Returned, row: usize| match row {
        0 => returned.state = 1,
        1 => returned.optional = 1,
        2 | 3 => returned.length += 1,
        4 => returned.unread = 1,
        _ => returned.unasked = 1,
    };
    let mut returned = Returned::default();
    for (row, (frame, header)) in [
        (data(OURS, FROM_DS, 1, 8), header(32, 0, 0xe4)),
        (data(OURS, FROM_DS, 2, 8), optional),
        (data(OURS, FROM_DS, 3, 8), header(40, 0, 0)),
        // A MIC cut from a frame that says it had none.
        (data(OURS, FROM_DS, 4, 8), header(32, 8, 0)),
        (unread, good),
        (data(OTHER, FROM_DS, 6, 8), good),
    ]
    .into_iter()
    .enumerate()
    {
        bench.lands(bench.ends.spares.pick().unwrap(), &frame, header);
        let mut round = bench.open();
        assert!(round.staged().is_none(), "row {row}");
        assert_eq!(round.close(), Rest::Signal);
        // The keeper is told of the spare that the service itself gave.
        assert_eq!(bench.up, [Up::Something, Up::Nothing], "row {row}");
        assert_eq!(bench.ends.spares.resting(), resting, "row {row}");
        expected(&mut returned, row);
        assert_eq!(bench.staging.returned(), returned, "row {row}");
    }
}

home!(Long, LongHome, LongSeries, "staged_test_long");

#[test]
fn a_joined_unit_is_read_and_rewritten_in_its_place_and_is_no_loan() {
    let (mut bench, _ring) = Bench::<LongHome>::new();
    let place: Place<'static, LONG> = Box::leak(Box::new([0; LONG]));
    // Opened by the MAC, 102 octets of it left, and the key changed since.
    let frame = data(OURS, FROM_DS | PROTECTED, 9, 78);
    bench.rules.earlier.set(true);
    bench.joined(place, &frame, header(102, 8, 0));
    let mut round = bench.open();
    let mut unit = round.staged().unwrap();
    assert!(matches!(unit, UnitHandle::Joined(_)));
    let read = round.unit(&unit);
    assert_eq!(read.bytes, frame);
    assert_eq!(
        read.meta.crypto,
        RxEvidence::HardwareObserved(RxCryptoStatus::VerifiedUnderAnEarlierKey)
    );
    let to = |ether_type_at| EthernetAddresses {
        destination: Eui48::new(OURS),
        source: Eui48::new(PEER),
        ether_type_at,
    };
    for outside in [11, 103] {
        assert_eq!(
            round.write_addresses(&mut unit, to(outside)),
            Err(OutsideTheUnit)
        );
        assert_eq!(round.unit(&unit).bytes, frame);
    }
    assert_eq!(round.write_addresses(&mut unit, to(38)), Ok(()));
    assert_eq!(round.unit(&unit).bytes[26..32], OURS);
    assert_eq!(round.unit(&unit).bytes[32..38], PEER);
    assert_eq!(round.unit(&unit).bytes[38..], frame[38..]);
    round.release(unit);
    assert_eq!(round.close(), Rest::Signal);
    assert_eq!(bench.up, [Up::Nothing, Up::Something]);
    assert_eq!(bench.ends.places.len(), 1);

    // Sealed as it was sent: it is given, without evidence of a key.
    bench.lands(
        bench.ends.spares.pick().unwrap(),
        &data(OURS, FROM_DS | PROTECTED, 10, 40),
        header(64, 0, 0),
    );
    let mut round = bench.open();
    let unit = round.staged().unwrap();
    assert_eq!(round.unit(&unit).meta.crypto, RxEvidence::Unavailable);
    round.release(unit);
    let _ = round.close();
}

home!(Dropped, DroppedHome, DroppedSeries, "staged_test_dropped");

#[test]
fn a_dropped_units_buffer_is_home_at_the_next_opening_and_its_place_at_the_stop() {
    let (mut bench, _ring) = Bench::<DroppedHome>::new();
    let resting = bench.ends.spares.resting();
    for number in 1..=2 {
        bench.lands(
            bench.ends.spares.pick().unwrap(),
            &data(OURS, FROM_DS, number, 8),
            header(32, 0, 0),
        );
    }
    let mut round = bench.open();
    drop(round.staged().unwrap());
    drop(round.staged().unwrap());
    assert_eq!(round.close(), Rest::Signal);
    assert_eq!(bench.ends.spares.resting(), resting - 2);
    // No loan is out, so no place is freed; both buffers go up.
    let round = bench.open();
    assert_eq!(round.reclaimed(), 0);
    let _ = round.close();
    assert_eq!(bench.ends.spares.resting(), resting);
    // Both places are taken, so what lands stays down, until the stop.
    bench.lands(
        bench.ends.spares.pick().unwrap(),
        &data(OURS, FROM_DS, 3, 8),
        header(32, 0, 0),
    );
    let mut round = bench.open();
    assert!(round.staged().is_none());
    assert_eq!(round.close(), Rest::Signal);
    bench.staging.stop(&bench.ends);
    let mut round = bench.open();
    let unit = round.staged().unwrap();
    assert_eq!(round.unit(&unit).bytes[NUMBER], 3);
    // The stop takes what was staged and not read, too.
    round.release(unit);
    let _ = round.close();
    assert_eq!(bench.ends.spares.resting(), resting);
}

home!(Any, AnyHome, AnySeries, "staged_test_any");

/// What happens around the port.
#[derive(Clone, Copy, Debug)]
enum Event {
    /// A good frame lands, where a spare rests.
    Lands,
    /// A round that lends what it is given.
    Lends,
    /// A round that takes nothing.
    Returns,
    /// The oldest loan comes home.
    Home,
    /// A round whose units are dropped by who took them.
    Drops,
}

/// In every order of six events no buffer is lost or had twice, and the units come in the order in
/// which they landed.
#[test]
fn in_every_order_each_buffer_is_somewhere_once() {
    const EVENTS: [Event; 5] = [
        Event::Lands,
        Event::Lends,
        Event::Returns,
        Event::Home,
        Event::Drops,
    ];
    const DEPTH: u32 = 6;
    let (mut bench, ring) = Bench::<AnyHome>::new();
    ring.into_iter()
        .for_each(|handle| bench.ends.spares.put(handle));
    let mut most = 0;
    for sequence in 0..EVENTS.len().pow(DEPTH) {
        let mut loans = std::collections::VecDeque::new();
        let mut seen = bench.next;
        for step in 0..DEPTH {
            let event = EVENTS[sequence / EVENTS.len().pow(step) % EVENTS.len()];
            match event {
                Event::Lands => {
                    // The queue down has room for all but the ring's own.
                    if bench.ends.down.len() < DOWN
                        && let Some(buffer) = bench.ends.spares.pick()
                    {
                        bench.next = bench.next.wrapping_add(1);
                        let frame = data(OURS, FROM_DS, bench.next, 8);
                        bench.lands(buffer, &frame, header(32, 0, 0));
                    }
                }
                Event::Lends | Event::Returns | Event::Drops => {
                    let mut round = bench.open();
                    while let Some(handle) = round.staged() {
                        let read = round.unit(&handle);
                        seen = seen.wrapping_add(1);
                        assert_eq!(read.bytes[NUMBER], seen, "{sequence}");
                        match event {
                            Event::Lends => loans.push_back(round.lend(lendable(handle))),
                            Event::Drops => drop(handle),
                            _ => round.release(handle),
                        }
                    }
                    let _ = round.close();
                }
                Event::Home => drop(loans.pop_front()),
            }
            let around = bench.ends.spares.resting()
                + AnyHome::SET.resting()
                + bench.ends.down.len()
                + loans.len();
            assert_eq!(around, COUNT, "{sequence} {event:?}");
            most = most.max(loans.len());
        }
        // Everything back for the next order: the stop for the places of what was dropped, a round
        // for the loans, and one for each unit down.
        loans.clear();
        bench.staging.stop(&bench.ends);
        for _ in 0..=DOWN {
            let mut round = bench.open();
            while let Some(unit) = round.staged() {
                round.release(unit);
            }
            let _ = round.close();
        }
        assert_eq!(bench.ends.spares.resting(), COUNT, "{sequence}");
    }
    // A loan keeps its place: never more of them than places.
    assert_eq!(most, STAGING);
}
