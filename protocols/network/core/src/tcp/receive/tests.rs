extern crate std;

use std::{vec, vec::Vec};

use oer_protocols_network_wire::checksum::Checksum;

use super::{BadChecksum, Dropped, Entered, ISLANDS, Island, NoBlock, ReceiveStore};
use crate::tcp::tests::{Chance, number, octets, pool, span};
use crate::{Brand, Pool, with_local_network};
use heapless::Deque;
use oer_protocols_network_wire::tcp::Span;

/// The window of `cells` cells of `size` octets.
fn whole(size: usize, cells: usize) -> Span {
    Span::up_to(size * cells)
}

/// The sum of a header under which `text` verifies.
fn header(text: &[u8]) -> Checksum {
    let rest = Checksum::new().with(text).finish();
    Checksum::new().with(&rest.to_be_bytes())
}

/// The stream's octets `from..to` arrive.
fn arrives<'m, B: Brand, const SIZE: usize, const N: usize>(
    store: &mut ReceiveStore<'_, 'm, B, SIZE>,
    pool: &mut Pool<'m, B, SIZE, N>,
    from: usize,
    to: usize,
) -> Entered {
    let text = octets(from, to);
    store
        .arrive(number(from), &text, header(&text), pool)
        .unwrap()
}

/// What the store must know, kept octet by octet.
struct Reference {
    /// By octet of the stream: whether it is held or was read.
    got: Vec<bool>,
    read: usize,
    edge: usize,
}

impl Reference {
    fn next(&self) -> usize {
        self.got.iter().take_while(|got| **got).count()
    }

    /// The runs of held octets past the first gap.
    fn islands(&self) -> Vec<(usize, usize)> {
        let mut islands = Vec::new();
        let mut at = self.next();
        while at < self.got.len() {
            let from = at + self.got[at..].iter().take_while(|got| !**got).count();
            at = from + self.got[from..].iter().take_while(|got| **got).count();
            if from < at {
                islands.push((from, at));
            }
        }
        islands
    }
}

/// Any segments, right and wrong, any reads, windows and blocks given back:
/// what is held, told and read is the stream, and the cells are the
/// window's, however its octets came.
fn any_order<const SIZE: usize, const CELLS: usize, const N: usize>(seeds: u64) -> [u32; 5] {
    let mut met = [0; 5];
    for seed in 0..seeds {
        with_local_network(|right| {
            let mut chance = Chance(seed);
            let mut pool: Pool<'_, _, SIZE, N> = pool(right);
            let mut cells = Deque::<_, CELLS>::new();
            let mut store: ReceiveStore<'_, '_, _, SIZE> = ReceiveStore::new(cells.as_mut_view());
            store.begin(number(0), whole(SIZE, CELLS), &mut pool);
            let mut reader = Vec::new();
            let mut known = Reference {
                got: vec![false; 400],
                read: 0,
                edge: 0,
            };
            for _ in 0..80 {
                let next = known.next();
                match chance.below(8) {
                    0 => {
                        let asked = chance.below(SIZE * CELLS + 3);
                        let now = store.open(span(asked)).octets();
                        assert!(next + now >= known.edge, "the edge went left");
                        assert!(next + now <= known.edge.max(next + asked));
                        known.edge = next + now;
                    }
                    1 => match store.read(&mut pool) {
                        Ok(Some(text)) => {
                            let to = known.read + text.octets().len();
                            assert!(to > known.read && to <= next);
                            assert_eq!(text.octets(), octets(known.read, to));
                            known.read = to;
                            reader.push(text);
                        }
                        Ok(None) => assert_eq!(known.read, next),
                        Err(NoBlock) => {
                            met[4] += 1;
                            assert!(known.read < next && pool.free() == 0);
                            assert!(!known.islands().is_empty());
                        }
                    },
                    2 => {
                        if !reader.is_empty() {
                            let text = reader.swap_remove(chance.below(reader.len()));
                            pool.give(text.into_block());
                        }
                    }
                    arrival => {
                        let from = (next + chance.below(SIZE * CELLS + 3)).saturating_sub(3);
                        let to = from + chance.below(SIZE + 3);
                        let mut text = octets(from, to);
                        let sum = header(&text);
                        let bad = arrival == 3 && from != to;
                        if bad {
                            text.iter_mut().for_each(|octet| *octet = !*octet);
                            text[0] ^= 1;
                        }
                        let free = pool.free();
                        let entered = store.arrive(number(from), &text, sum, &mut pool);
                        if bad {
                            assert_eq!(entered, Err(BadChecksum));
                            assert_eq!(pool.free(), free, "a bad segment holds no cell");
                        } else {
                            let new = from.max(next)..to.min(known.edge);
                            let before = known.got.clone();
                            known.got[new.start..new.end.max(new.start)].fill(true);
                            let expected = if new.is_empty() {
                                Entered::Nothing
                            } else if known.islands().len() > ISLANDS {
                                Entered::Dropped(Dropped::Islands)
                            } else if entered == Ok(Entered::Dropped(Dropped::Memory)) {
                                Entered::Dropped(Dropped::Memory)
                            } else if known.next() != next {
                                Entered::Next(span(known.next() - next))
                            } else {
                                Entered::PastGap
                            };
                            assert_eq!(entered, Ok(expected));
                            match expected {
                                Entered::Dropped(why) => {
                                    met[why as usize] += 1;
                                    known.got = before;
                                    assert_eq!(pool.free(), free, "a dropped one neither");
                                    if why == Dropped::Memory {
                                        // More than was free, or it were kept.
                                        let past = new.end.div_ceil(SIZE) + 1;
                                        assert!(free < past);
                                    }
                                }
                                Entered::Next(_) => met[2] += 1,
                                Entered::PastGap => met[3] += 1,
                                Entered::Nothing => {}
                            }
                        }
                    }
                }
                let next = known.next();
                assert_eq!(store.next(), number(next));
                assert_eq!(store.window(), span(known.edge - next));
                assert_eq!(store.unread(), span(next - known.read));
                let islands: Vec<_> = known
                    .islands()
                    .iter()
                    .map(|(from, to)| Island {
                        from: number(*from),
                        to: number(*to),
                    })
                    .collect();
                assert_eq!(store.islands(), islands);
                let last = known.islands().last().map_or(next, |(_, to)| *to);
                let held = store.blocks();
                assert!(held * SIZE >= last - known.read, "no cell for what is held");
                assert!(
                    held * SIZE < last - known.read + 2 * SIZE,
                    "a cell for nothing"
                );
                assert!(held <= CELLS);
                assert_eq!(pool.free() + held + reader.len(), N, "a block is lost");
            }
            store.release(&mut pool);
            assert_eq!((store.blocks(), store.window()), (0, span(0)));
            assert_eq!(pool.free() + reader.len(), N);
        });
    }
    met
}

#[test]
fn what_is_held_and_read_is_the_stream_however_it_came() {
    let mut met = [0; 5];
    for run in [
        any_order::<4, 4, 6>(150),
        any_order::<2, 16, 20>(150),
        any_order::<1, 12, 12>(50),
        any_order::<16, 1, 2>(50),
        any_order::<5, 3, 3>(50),
    ] {
        for (all, one) in met.iter_mut().zip(run) {
            *all += one;
        }
    }
    // Islands, memory, next, past a gap, no block to read into: each often.
    assert!(met.iter().all(|times| *times > 25), "{met:?}");
}

/// A window filled by segments of one octet takes no cell more than one
/// filled by a single segment.
#[test]
fn a_peers_segments_do_not_choose_the_memory() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 64, 8> = pool(right);
        let mut cells = Deque::<_, 4>::new();
        let mut store: ReceiveStore<'_, '_, _, 64> = ReceiveStore::new(cells.as_mut_view());
        store.begin(number(0), whole(64, 4), &mut pool);
        assert_eq!(store.open(span(256)), span(256));
        for at in (1..256).rev() {
            assert_eq!(arrives(&mut store, &mut pool, at, at + 1), Entered::PastGap);
        }
        assert_eq!((store.blocks(), store.islands().len()), (4, 1));
        assert_eq!(
            arrives(&mut store, &mut pool, 0, 1),
            Entered::Next(span(256))
        );
        for cell in 0..4 {
            let text = store.read(&mut pool).unwrap().unwrap();
            assert_eq!(text.octets(), octets(cell * 64, cell * 64 + 64));
        }
        assert_eq!(store.blocks(), 0);
    });
}

/// The text before a gap is read at once, in a block of its own, and the
/// cell gives the rest when the gap is filled.
#[test]
fn a_gap_in_a_cell_holds_back_nothing_before_it() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 16, 2> = pool(right);
        let mut cells = Deque::<_, 1>::new();
        let mut store: ReceiveStore<'_, '_, _, 16> = ReceiveStore::new(cells.as_mut_view());
        store.begin(number(0), whole(16, 1), &mut pool);
        store.open(span(16));
        arrives(&mut store, &mut pool, 0, 5);
        arrives(&mut store, &mut pool, 9, 12);
        let first = store.read(&mut pool).unwrap().unwrap();
        assert_eq!(first.octets(), octets(0, 5));
        assert_eq!((store.blocks(), pool.free()), (1, 0));
        assert!(store.read(&mut pool).unwrap().is_none());
        // One more, and nowhere to put it until a block comes back.
        arrives(&mut store, &mut pool, 5, 6);
        assert!(matches!(store.read(&mut pool), Err(NoBlock)));
        assert_eq!(store.unread(), span(1));
        assert_eq!(arrives(&mut store, &mut pool, 6, 9), Entered::Next(span(6)));
        let second = store.read(&mut pool).unwrap().unwrap();
        assert_eq!(second.octets(), octets(5, 12));
        pool.give(first.into_block());
        pool.give(second.into_block());
        assert_eq!(pool.free(), 2);
    });
}

/// A window grows as the reader reads, up to what the cells hold, and what
/// was announced is never taken back.
#[test]
fn the_edge_follows_the_reader_and_never_goes_left() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 8, 4> = pool(right);
        let mut cells = Deque::<_, 2>::new();
        let mut store: ReceiveStore<'_, '_, _, 8> = ReceiveStore::new(cells.as_mut_view());
        store.begin(number(0), whole(8, 2), &mut pool);
        assert_eq!(store.window(), span(0));
        assert_eq!(arrives(&mut store, &mut pool, 0, 4), Entered::Nothing);
        assert_eq!(store.open(span(100)), span(16));
        arrives(&mut store, &mut pool, 0, 8);
        assert_eq!(store.open(span(2)), span(8));
        assert_eq!(store.open(span(16)), span(8));
        let text = store.read(&mut pool).unwrap().unwrap();
        assert_eq!(store.window(), span(8));
        assert_eq!(store.open(span(16)), span(16));
        pool.give(text.into_block());
    });
}

/// What a stream left unread is not in the next one.
#[test]
fn a_store_begins_again_empty_and_closed() {
    with_local_network(|right| {
        let mut pool: Pool<'_, _, 8, 4> = pool(right);
        let mut cells = Deque::<_, 2>::new();
        let mut store: ReceiveStore<'_, '_, _, 8> = ReceiveStore::new(cells.as_mut_view());
        store.begin(number(0), whole(8, 2), &mut pool);
        store.open(span(16));
        arrives(&mut store, &mut pool, 0, 3);
        arrives(&mut store, &mut pool, 10, 12);
        store.begin(number(50), whole(8, 2), &mut pool);
        assert_eq!((store.blocks(), pool.free()), (0, 4));
        assert_eq!((store.next(), store.window()), (number(50), span(0)));
        assert!(store.islands().is_empty());
        store.open(span(16));
        assert_eq!(
            arrives(&mut store, &mut pool, 50, 53),
            Entered::Next(span(3))
        );
        let text = store.read(&mut pool).unwrap().unwrap();
        assert_eq!(text.octets(), octets(50, 53));
    });
}

/// The window is its holder's number of blocks, whatever is asked for and
/// free. The number may grow; one that is less changes nothing.
#[test]
fn a_window_is_no_larger_than_its_number() {
    with_local_network(|right| {
        let mut pool = pool::<_, 8, 8>(right);
        let mut cells = Deque::<_, 4>::new();
        let mut store: ReceiveStore<'_, '_, _, 8> = ReceiveStore::new(cells.as_mut_view());
        let blocks = |blocks| whole(8, blocks);
        store.begin(number(0), blocks(2), &mut pool);
        assert_eq!(store.room(8).octets(), 16);
        assert_eq!(store.open(blocks(4)).octets(), 16);
        store.grow(blocks(1));
        assert_eq!(store.room(8).octets(), 16);
        assert_eq!(store.open(blocks(4)).octets(), 16);
        store.grow(blocks(3));
        assert_eq!(store.room(8).octets(), 24);
        assert_eq!(store.open(blocks(4)).octets(), 24);
    });
}
