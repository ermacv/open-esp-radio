//! The service over the order and the walker that follows links
//! (`oer_ip_espressif_wifi_mac_model`): what it takes from
//! each place, what it sends down, and which units it asks about.

use std::{boxed::Box, cell::RefCell, collections::VecDeque, vec::Vec};

use oer_ip_espressif_wifi_mac_model::{Air, Buffer, FLOOR, Fate, Model, SIZE};
use oer_ip_espressif_wifi_mac_receive_order::{Pointer, RebindBlocked, ReceiveList};
use oer_portable_memory_hand_over::{AffineSpscQueue, Lending};
use oer_portable_values_bounded::Index;

use super::*;

/// The list's descriptors, and the slots of the queue down.
const N: usize = 8;

/// A long place of three buffers, the longest unit.
const L: usize = 3 * SIZE;

/// The frame of a chain over three descriptors, which fills most of a place.
const CHAIN: usize = 600;

/// The frame of a chain longer than a place, over four.
const LONGER: usize = 800;

/// Spares that rest in the order in which they were given.
#[derive(Default)]
struct Pool(RefCell<VecDeque<Buffer>>);

impl Spares for Pool {
    type Buffer = Buffer;

    fn put(&self, buffer: Buffer) {
        self.0.borrow_mut().push_back(buffer);
    }

    fn pick(&self) -> Option<Buffer> {
        self.0.borrow_mut().pop_front()
    }
}

fn serial(buffer: &Buffer) -> u32 {
    buffer.frame.map_or(0, |frame| frame.serial)
}

/// What came down: a frame's serial and the bytes its reader is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Came {
    Rebound(u32, usize),
    Joined(u32, usize),
}

/// A list with its walker, and what its service is given.
struct Bench {
    model: Model<N>,
    list: ReceiveList<N>,
    pool: Pool,
    /// Long places up.
    places: usize,
    /// Free slots down.
    down: usize,
}

/// What one service left.
#[derive(Debug, Eq, PartialEq)]
struct Report {
    served: Served,
    came: Vec<Came>,
    /// Spares and long places not taken.
    spares: usize,
    places: usize,
    /// The descriptors that the order was asked about.
    asked: Vec<usize>,
}

impl Bench {
    /// A published list with `spares` at rest, `places` long places and every slot down
    /// free.
    fn new(spares: usize, places: usize) -> Self {
        let pool = Pool::default();
        for id in 0..spares {
            pool.put(Buffer {
                id: 1000 + u32::try_from(id).unwrap(),
                frame: None,
            });
        }
        Self {
            model: Model::published(),
            list: ReceiveList::published::<Model<N>, 0>(),
            pool,
            places,
            down: N,
        }
    }

    /// A frame of `bytes` for this receiver: its serial.
    fn air(&mut self, bytes: usize) -> u32 {
        let (serial, fate) = self.model.air(bytes, Air::Addressed);
        assert_eq!(fate, Fate::Stored);
        serial
    }

    /// One service, whose walk ends well.
    fn serve(&mut self) -> Report {
        let store = Box::leak(Box::new([[0_u8; L]; 4]));
        let mut down = AffineSpscQueue::<Down<'_, Buffer, L>, N>::new();
        let places = Box::leak(Box::new(Lending::<&mut [u8; L], 4>::new()));
        let (down_tx, down_rx) = down.split();
        let (mut lender, _) = places.of(store.each_mut());
        // Those that are not to be had are out.
        let _out: Vec<_> = (self.places..4).map(|_| lender.lend()).collect();
        for _ in self.down..N {
            let buffer = Buffer { id: 0, frame: None };
            let len = FrameBytes::new(0);
            down_tx.try_send(Down::Rebound { buffer, len }).unwrap();
        }
        let mut ends = Ends::<'_, '_, Pool, L, L, N, 4> {
            down: down_tx,
            spares: &self.pool,
            places: lender,
        };
        self.model.take_asked();
        let mut walk = self.list.walk(&mut self.model);
        let served = ends.serve(&mut walk);
        assert_eq!(walk.end(), Ok(()));
        let asked = self.model.take_asked();
        let left = ends.places.at_home();
        let came = core::iter::from_fn(|| down_rx.try_receive().ok())
            .filter_map(|down| match down {
                Down::Rebound { buffer, len } => buffer
                    .frame
                    .map(|_| Came::Rebound(serial(&buffer), len.get())),
                Down::Joined { place, len } => {
                    let [first, ..] = **place;
                    assert!(place.iter().take(len.get()).all(|octet| *octet == first));
                    Some(Came::Joined(u32::from(first), len.get()))
                }
            })
            .collect();
        self.places = left;
        Report {
            served,
            came,
            spares: self.pool.0.borrow().len(),
            places: left,
            asked,
        }
    }

    /// `NEXT` reads as the descriptor `at`: a unit that lies there may not leave.
    fn next_at(&mut self, at: usize) {
        self.model.reads_next = Some(Pointer::At(Index::new(at).unwrap()));
    }
}

const fn served(rebound: u32, joined: u32, longer: u32, stop: Stop) -> Served {
    Served {
        rebound,
        joined,
        longer,
        stop,
    }
}

#[test]
fn singles_are_rebound_for_spares_and_chains_joined_into_places_in_order() {
    let mut bench = Bench::new(3, 2);
    let (a, b) = (bench.air(100), bench.air(CHAIN));
    let (c, d) = (bench.air(150), bench.air(20));
    let report = bench.serve();
    assert_eq!(report.served, served(3, 1, 0, Stop::Walked));
    assert_eq!(
        report.came,
        [
            Came::Rebound(a, 100),
            Came::Joined(b, FLOOR + CHAIN),
            Came::Rebound(c, 150),
            Came::Rebound(d, 20),
        ]
    );
    assert_eq!((report.spares, report.places), (0, 1));
    assert_eq!(bench.model.armed(), N);
}

/// The first slot down is asked for before the walk is: with none, no unit is looked at.
#[test]
fn a_full_down_queue_asks_no_unit() {
    let mut bench = Bench::new(1, 1);
    bench.air(100);
    bench.down = 0;
    let report = bench.serve();
    assert_eq!(report.served, served(0, 0, 0, Stop::DownFull));
    assert_eq!(report.came, []);
    assert_eq!((report.spares, report.places), (1, 1));
    assert_eq!(report.asked, [] as [usize; 0]);
}

#[test]
fn the_down_queue_filling_mid_service_leaves_the_rest_unasked() {
    let mut bench = Bench::new(3, 0);
    let (a, b, c) = (bench.air(10), bench.air(20), bench.air(30));
    bench.down = 2;
    let report = bench.serve();
    assert_eq!(report.served, served(2, 0, 0, Stop::DownFull));
    assert_eq!(report.came, [Came::Rebound(a, 10), Came::Rebound(b, 20)]);
    assert_eq!(report.spares, 1);
    assert_eq!(report.asked, [0, 1], "the third unit was not asked");
    // It stayed, and the next service gives it.
    bench.down = N;
    assert_eq!(bench.serve().came, [Came::Rebound(c, 30)]);
}

#[test]
fn a_single_without_a_spare_is_left_and_nothing_after_it_is_asked() {
    let mut bench = Bench::new(0, 1);
    let (a, b) = (bench.air(100), bench.air(CHAIN));
    let report = bench.serve();
    assert_eq!(report.served, served(0, 0, 0, Stop::NoSpare));
    assert_eq!(report.came, []);
    // The place was not taken for the chain behind it.
    assert_eq!(report.places, 1);
    assert_eq!(report.asked, [0]);
    // A spare that comes back takes it, and the walk goes on.
    bench.pool.put(Buffer {
        id: 1000,
        frame: None,
    });
    assert_eq!(
        bench.serve().came,
        [Came::Rebound(a, 100), Came::Joined(b, FLOOR + CHAIN)]
    );
}

/// The unit is asked for its proof before the spare is taken.
#[test]
fn a_blocked_single_takes_no_spare() {
    let mut bench = Bench::new(1, 1);
    let a = bench.air(100);
    bench.air(100);
    bench.next_at(0);
    let report = bench.serve();
    let stop = Stop::Blocked(RebindBlocked::AtNext);
    assert_eq!(report.served, served(0, 0, 0, stop));
    assert_eq!(report.came, []);
    assert_eq!(report.spares, 1);
    assert_eq!(report.asked, [0]);
    // The walker gone on, the same unit is given first.
    bench.model.reads_next = None;
    assert_eq!(bench.serve().came, [Came::Rebound(a, 100)]);
}

#[test]
fn a_chain_without_a_place_is_left_and_nothing_after_it_is_asked() {
    let mut bench = Bench::new(1, 0);
    let a = bench.air(CHAIN);
    bench.air(100);
    let report = bench.serve();
    assert_eq!(report.served, served(0, 0, 0, Stop::NoPlace));
    assert_eq!(report.came, []);
    assert_eq!(report.spares, 1);
    assert_eq!(report.asked, [0, 1, 2]);
    bench.places = 1;
    let came = bench.serve().came;
    assert_eq!(came.first(), Some(&Came::Joined(a, FLOOR + CHAIN)));
}

#[test]
fn a_chain_longer_than_a_place_is_discarded_and_counted_and_takes_no_place() {
    let mut bench = Bench::new(1, 1);
    bench.air(LONGER);
    let b = bench.air(300);
    let report = bench.serve();
    // The chain behind it got the one place.
    assert_eq!(report.served, served(0, 1, 1, Stop::Walked));
    assert_eq!(report.came, [Came::Joined(b, FLOOR + 300)]);
    assert_eq!((report.spares, report.places), (1, 0));
    assert_eq!(bench.model.armed(), N);
}

/// `NEXT` stands at a chain's last descriptor: it is neither joined nor discarded, its place
/// stays, and nothing behind it is asked.
#[test]
fn a_blocked_chain_takes_no_place_and_a_blocked_discard_stops() {
    for (bytes, last) in [(CHAIN, 2), (LONGER, 3)] {
        let mut bench = Bench::new(1, 1);
        let a = bench.air(bytes);
        bench.air(100);
        bench.next_at(last);
        let report = bench.serve();
        let stop = Stop::Blocked(RebindBlocked::AtNext);
        assert_eq!(report.served, served(0, 0, 0, stop), "{bytes}");
        assert_eq!(report.came, []);
        assert_eq!((report.spares, report.places), (1, 1));
        assert_eq!(report.asked, (0..=last).collect::<Vec<_>>());
        // The walker gone on, the chain is what it was.
        bench.model.reads_next = None;
        let next = bench.serve();
        if bytes == CHAIN {
            assert_eq!(next.came.first(), Some(&Came::Joined(a, FLOOR + CHAIN)));
        } else {
            assert_eq!((next.served.longer, next.places), (1, 1));
        }
    }
}

/// A chain over the walker's whole list, longer than a place: the held descriptor is
/// appended, the chain counted, and a frame after it is given.
#[test]
fn a_whole_list_chain_is_counted_and_receive_goes_on() {
    let mut bench = Bench::new(1, 1);
    // `(FLOOR + bytes).div_ceil(SIZE) == N - 1`.
    let (_, fate) = bench.model.air(1_650, Air::Unacknowledged);
    assert_eq!(fate, Fate::Stored);
    assert_eq!(bench.serve().served, served(0, 0, 1, Stop::Walked));
    let after = bench.air(100);
    assert_eq!(bench.serve().came, [Came::Rebound(after, 100)]);
    assert_eq!(bench.places, 1);
}
