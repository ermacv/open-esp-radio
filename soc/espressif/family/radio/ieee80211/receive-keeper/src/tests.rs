//! The keeper against a scripted walk that logs what is asked of it, so the
//! entry's order is checked by what was taken from each queue at each step.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::vec::Vec;

use oer_portable_memory_hand_over::AffineSpscQueue;

use super::*;

const L: usize = 8;

/// Spares that rest in the order in which they were given.
struct Pool(RefCell<VecDeque<u32>>);

impl Spares for Pool {
    type Buffer = u32;

    fn put(&self, buffer: u32) {
        self.0.borrow_mut().push_back(buffer);
    }

    fn pick(&self) -> Option<u32> {
        self.0.borrow_mut().pop_front()
    }
}

/// What the fake walk was asked, in order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Next,
    Exchange,
    Rebind { spare: u32 },
    Fit,
    Join,
    Discard,
}

/// Whether the fake walk lets a step through.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Open,
    Blocked,
}

/// A unit the fake walk offers.
#[derive(Clone, Copy, Debug)]
enum Fake {
    Single {
        buffer: u32,
        len: usize,
        exchange: Gate,
    },
    Chain {
        len: usize,
        fit: Gate,
        discard: Gate,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Reason;

struct Script {
    units: Vec<Fake>,
    at: usize,
    asked: Vec<Asked>,
}

impl Script {
    fn new(units: &[Fake]) -> Self {
        Self {
            units: units.to_vec(),
            at: 0,
            asked: Vec::new(),
        }
    }
}

struct FakeSingle<'s> {
    script: &'s mut Script,
    buffer: u32,
    len: usize,
    exchange: Gate,
}

struct FakeExchange<'s> {
    script: &'s mut Script,
    buffer: u32,
}

struct FakeChain<'s> {
    script: &'s mut Script,
    len: usize,
    fit: Gate,
    discard: Gate,
}

struct FakeFit<'s> {
    script: &'s mut Script,
    len: usize,
}

impl Walk for Script {
    type Buffer = u32;
    type Blocked = Reason;
    type Single<'u> = FakeSingle<'u>;
    type Chain<'u> = FakeChain<'u>;

    fn next_unit(&mut self) -> Option<Unit<FakeSingle<'_>, FakeChain<'_>>> {
        self.asked.push(Asked::Next);
        let unit = *self.units.get(self.at)?;
        self.at += 1;
        Some(match unit {
            Fake::Single {
                buffer,
                len,
                exchange,
            } => Unit::Single(FakeSingle {
                script: self,
                buffer,
                len,
                exchange,
            }),
            Fake::Chain { len, fit, discard } => Unit::Chain(FakeChain {
                script: self,
                len,
                fit,
                discard,
            }),
        })
    }
}

impl<'s> Single for FakeSingle<'s> {
    type Buffer = u32;
    type Blocked = Reason;
    type Exchange = FakeExchange<'s>;

    fn frame_len(&self) -> FrameBytes {
        FrameBytes::new(self.len)
    }

    fn exchange(self) -> Result<FakeExchange<'s>, (Reason, Self)> {
        self.script.asked.push(Asked::Exchange);
        if self.exchange == Gate::Blocked {
            return Err((Reason, self));
        }
        Ok(FakeExchange {
            script: self.script,
            buffer: self.buffer,
        })
    }
}

impl Exchange for FakeExchange<'_> {
    type Buffer = u32;

    fn rebind(self, spare: u32) -> u32 {
        self.script.asked.push(Asked::Rebind { spare });
        self.buffer
    }
}

impl<'s> Chain for FakeChain<'s> {
    type Blocked = Reason;
    type Fit<const P: usize> = FakeFit<'s>;

    fn fit<const P: usize>(self) -> Result<FakeFit<'s>, (FitRefused<Reason>, Self)> {
        self.script.asked.push(Asked::Fit);
        if self.fit == Gate::Blocked {
            return Err((FitRefused::Blocked(Reason), self));
        }
        if self.len > P {
            return Err((FitRefused::Longer, self));
        }
        Ok(FakeFit {
            script: self.script,
            len: self.len,
        })
    }

    fn discard(self) -> Result<(), (Reason, Self)> {
        self.script.asked.push(Asked::Discard);
        if self.discard == Gate::Blocked {
            return Err((Reason, self));
        }
        Ok(())
    }
}

impl<const P: usize> Fit<P> for FakeFit<'_> {
    fn join(self, place: &mut [u8; P]) -> UnitBytes {
        self.script.asked.push(Asked::Join);
        for byte in place.iter_mut().take(self.len) {
            *byte = 0xA5;
        }
        UnitBytes::new(self.len)
    }
}

/// What came down, without the places' identity.
#[derive(Debug, Eq, PartialEq)]
enum Came {
    Rebound(u32, usize),
    Joined(usize),
}

/// Serve `units` with `spares` and `places` long places up, `down` slots
/// free: the report, what came down, what stayed in each up queue, and what
/// the walk was asked.
fn run(
    units: &[Fake],
    spares: &[u32],
    places: usize,
    down: usize,
) -> (Served<Reason>, Vec<Came>, Vec<u32>, usize, Vec<Asked>) {
    let mut store = [[0_u8; L]; 4];
    let mut down_queue = AffineSpscQueue::<Down<'_, u32, L>, 4>::new();
    let pool = Pool(RefCell::new(spares.iter().copied().collect()));
    let mut place_queue = AffineSpscQueue::<Place<'_, L>, 4>::new();
    let (down_tx, down_rx) = down_queue.split();
    let (place_tx, place_rx) = place_queue.split();
    // Fill the down queue to leave `down` slots.
    for _ in down..4 {
        down_tx
            .try_send(Down::Rebound {
                buffer: u32::MAX,
                len: FrameBytes::new(0),
            })
            .unwrap();
    }
    for place in store.iter_mut().take(places) {
        place_tx.try_send(place).unwrap();
    }
    let mut script = Script::new(units);
    let mut ends = Ends::<'_, '_, Pool, L, L, 4, 4> {
        down: down_tx,
        spares: &pool,
        places: place_rx,
    };
    let served = ends.serve(&mut script);
    let mut came = Vec::new();
    while let Ok(down) = down_rx.try_receive() {
        match down {
            Down::Rebound {
                buffer: u32::MAX, ..
            } => {}
            Down::Rebound { buffer, len } => came.push(Came::Rebound(buffer, len.get())),
            Down::Joined { place, len } => {
                let len = len.get();
                assert!(place.iter().take(len).all(|&byte| byte == 0xA5));
                came.push(Came::Joined(len));
            }
        }
    }
    let mut places_left = 0;
    while ends.places.try_receive().is_ok() {
        places_left += 1;
    }
    let left = pool.0.into_inner().into();
    (served, came, left, places_left, script.asked)
}

const fn single(buffer: u32, len: usize) -> Fake {
    Fake::Single {
        buffer,
        len,
        exchange: Gate::Open,
    }
}

const fn chain(len: usize) -> Fake {
    Fake::Chain {
        len,
        fit: Gate::Open,
        discard: Gate::Open,
    }
}

#[test]
fn singles_are_rebound_for_spares_and_chains_joined_into_places_in_order() {
    let (served, came, left, places, asked) = run(
        &[single(1, 100), chain(6), single(2, 50)],
        &[10, 11, 12],
        2,
        4,
    );
    assert_eq!(
        served,
        Served {
            rebound: 2,
            joined: 1,
            longer: 0,
            stop: Stop::Walked,
        }
    );
    assert_eq!(
        came,
        [Came::Rebound(1, 100), Came::Joined(6), Came::Rebound(2, 50)]
    );
    assert_eq!((left, places), (std::vec![12], 1));
    assert_eq!(
        asked,
        [
            Asked::Next,
            Asked::Exchange,
            Asked::Rebind { spare: 10 },
            Asked::Next,
            Asked::Fit,
            Asked::Join,
            Asked::Next,
            Asked::Exchange,
            Asked::Rebind { spare: 11 },
            Asked::Next,
        ]
    );
}

#[test]
fn a_full_down_queue_asks_no_unit() {
    let (served, came, left, places, asked) = run(&[single(1, 100)], &[10], 1, 0);
    assert_eq!(served.stop, Stop::DownFull);
    assert_eq!((came, left, places), (Vec::new(), std::vec![10], 1));
    assert_eq!(asked, []);
}

#[test]
fn a_single_without_a_spare_is_left_after_its_proof() {
    let (served, came, _, places, asked) = run(&[single(1, 100), single(2, 100)], &[], 1, 4);
    assert_eq!((served.rebound, served.stop), (0, Stop::NoSpare));
    assert!(came.is_empty());
    // The place was not taken; nothing after the single was asked.
    assert_eq!(places, 1);
    assert_eq!(asked, [Asked::Next, Asked::Exchange]);
}

#[test]
fn a_blocked_single_takes_no_spare() {
    let blocked = Fake::Single {
        buffer: 1,
        len: 100,
        exchange: Gate::Blocked,
    };
    let (served, came, left, _, asked) = run(&[blocked, single(2, 100)], &[10], 1, 4);
    assert_eq!(served.stop, Stop::Blocked(Reason));
    assert!(came.is_empty());
    assert_eq!(left, [10]);
    assert_eq!(asked, [Asked::Next, Asked::Exchange]);
}

#[test]
fn a_chain_without_a_place_is_left_after_its_proof() {
    let (served, came, left, _, asked) = run(&[chain(6), single(2, 100)], &[10], 0, 4);
    assert_eq!(served.stop, Stop::NoPlace);
    assert!(came.is_empty());
    assert_eq!(left, [10]);
    assert_eq!(asked, [Asked::Next, Asked::Fit]);
}

#[test]
fn a_chain_longer_than_a_place_is_discarded_and_counted_and_takes_no_place() {
    let (served, came, _, places, asked) = run(&[chain(L + 1), chain(L)], &[], 1, 4);
    assert_eq!(
        served,
        Served {
            rebound: 0,
            joined: 1,
            longer: 1,
            stop: Stop::Walked,
        }
    );
    assert_eq!((came, places), (std::vec![Came::Joined(L)], 0));
    assert_eq!(
        asked,
        [
            Asked::Next,
            Asked::Fit,
            Asked::Discard,
            Asked::Next,
            Asked::Fit,
            Asked::Join,
            Asked::Next,
        ]
    );
}

#[test]
fn a_blocked_chain_takes_no_place_and_a_blocked_discard_stops() {
    let blocked = Fake::Chain {
        len: 6,
        fit: Gate::Blocked,
        discard: Gate::Open,
    };
    let (served, _, _, places, asked) = run(&[blocked], &[], 1, 4);
    assert_eq!((served.stop, places), (Stop::Blocked(Reason), 1));
    assert_eq!(asked, [Asked::Next, Asked::Fit]);
    let longer = Fake::Chain {
        len: L + 1,
        fit: Gate::Open,
        discard: Gate::Blocked,
    };
    let (served, _, _, places, asked) = run(&[longer, chain(6)], &[], 1, 4);
    assert_eq!(
        (served.longer, served.stop, places),
        (0, Stop::Blocked(Reason), 1)
    );
    assert_eq!(asked, [Asked::Next, Asked::Fit, Asked::Discard]);
}

#[test]
fn the_down_queue_filling_mid_service_leaves_the_rest_unasked() {
    let (served, came, left, _, asked) = run(
        &[single(1, 10), single(2, 20), single(3, 30)],
        &[10, 11, 12],
        0,
        2,
    );
    assert_eq!((served.rebound, served.stop), (2, Stop::DownFull));
    assert_eq!(came, [Came::Rebound(1, 10), Came::Rebound(2, 20)]);
    assert_eq!(left, [12]);
    assert_eq!(asked.iter().filter(|&&each| each == Asked::Next).count(), 2);
}
