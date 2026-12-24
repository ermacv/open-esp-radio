//! Model checks of the set over every schedule of at most [`PREEMPTIONS`].

extern crate std;

use core::sync::atomic::Ordering::Relaxed;
use std::vec::Vec;

use loom::{sync::Arc, sync::atomic::AtomicUsize, thread};

use super::*;
use crate::arena::tests::Rx;

/// A schedule's preemptions at most.
const PREEMPTIONS: usize = 4;

/// A set, and for each buffer what stands for its bytes. They are read and written in no order of
/// their own, so a holder sees the last one's only where the set orders the two.
struct Bench {
    set: HandleSet<Rx>,
    bytes: [AtomicUsize; Rx::COUNT],
}

impl Bench {
    /// `handle`'s holder reads the buffer and writes one more: two holders at once, or a stale
    /// reading, lose one.
    fn touch(&self, handle: &Handle<Rx>) {
        let bytes = &self.bytes[usize::from(handle.index)];
        bytes.store(bytes.load(Relaxed) + 1, Relaxed);
    }

    /// `most` handles taken, each touched.
    fn drain(&self, most: usize) -> Vec<u16> {
        let mut taken = Vec::new();
        while taken.len() < most {
            match self.set.pick() {
                Some(handle) => {
                    self.touch(&handle);
                    taken.push(handle.index);
                }
                // Whoever puts must run.
                None => thread::yield_now(),
            }
        }
        taken.sort_unstable();
        taken
    }

    fn touches(&self, index: u16) -> usize {
        self.bytes[usize::from(index)].load(Relaxed)
    }
}

fn check(run: impl Fn(Arc<Bench>) + Send + Sync + 'static) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(PREEMPTIONS);
    model.check(move || {
        run(Arc::new(Bench {
            set: HandleSet::new(),
            bytes: core::array::from_fn(|_| AtomicUsize::new(0)),
        }));
    });
}

/// Several put against one that takes: each handle comes once, with all that its holder did, from
/// one word and from two.
#[test]
fn several_put_and_one_takes() {
    for pair in [[0, 1], [0, 32]] {
        check(move |bench| {
            for index in pair {
                let bench = Arc::clone(&bench);
                thread::spawn(move || {
                    let handle = Handle::full(index);
                    bench.touch(&handle);
                    bench.set.put(handle);
                });
            }
            assert_eq!(bench.drain(2), pair);
            assert!(bench.set.pick().is_none());
            assert_eq!(pair.map(|index| bench.touches(index)), [2, 2]);
        });
    }
}

/// Two take against each other, and one of them puts again: no handle is had twice, none is lost,
/// and who has one after the other has all that the other did.
#[test]
fn two_take() {
    check(|bench| {
        for index in [0, 1] {
            bench.set.put(Handle::full(index));
        }
        let other = {
            let bench = Arc::clone(&bench);
            thread::spawn(move || {
                let handle = bench.set.pick().expect("two rest, and the first takes one");
                bench.touch(&handle);
                bench.set.put(handle);
            })
        };
        let mine = bench.set.pick().expect("two rest, and the other takes one");
        bench.touch(&mine);
        other.join().unwrap();
        let rest = bench.drain(1);
        assert_ne!(rest, [mine.index]);
        assert!(bench.set.pick().is_none());
        assert_eq!(bench.touches(0) + bench.touches(1), 3);
    });
}
