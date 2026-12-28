extern crate std;

use core::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::task::{Wake, Waker};
use std::vec::Vec;

use super::*;
use crate::arena::{Arena, tests::Ln};
use oer_portable_memory_placement::{OfOneTest, Own};

/// The tests' home: its set, and how often who waits was told.
struct Port;

static SET: HandleSet<Ln> = HandleSet::new();
static TOLD: AtomicU32 = AtomicU32::new(0);

impl Home for Port {
    type Brand = Ln;
    const SET: UncachedRef<HandleSet<Ln>> = UncachedRef::host(&SET);
}

/// Who waits for a loan.
struct Waits;

impl Wake for Waits {
    fn wake(self: Arc<Self>) {
        // The handle rests already when its home is told.
        assert_ne!(SET.resting(), 0);
        TOLD.fetch_add(1, Ordering::Relaxed);
    }
}

// The size on the chip: a reference and a handle, and nothing of the home.
const _: () = {
    if size_of::<Loan<Port, 96>>() > size_of::<usize>() + 8 {
        panic!("a loan is a reference and a handle");
    }
};

// One test holds the place: a brand's right comes once.
#[test]
fn a_loan_gives_its_own_bytes_and_comes_home_whole_by_its_drop() {
    fn crosses<T: Send + 'static>(_: &T) {}

    let (arena, fresh) = Arena::<Ln, 96>::claim(Own::right());
    let mut handles: Vec<Handle<Ln>> = fresh.into_iter().collect();
    for (value, handle) in (1..).zip(&mut handles) {
        arena.bytes_mut(handle).fill(value);
    }
    let last = handles.pop().unwrap();
    let mut second: Loan<Port, 96> = arena.loan(arena.hold(handles.pop().unwrap()));
    let first: Loan<Port, 96> = arena.loan(arena.hold(handles.pop().unwrap()));
    crosses(&first);
    assert_eq!(
        (first.bytes(), second.bytes()),
        (&[1; 24][..], &[2; 24][..])
    );

    // A step inside the bytes, and one past them, which changes nothing.
    second.bytes_mut()[4] = 9;
    assert_eq!(second.advance(4), Ok(()));
    assert_eq!((second.bytes().len(), second.bytes()[0]), (20, 9));
    assert_eq!(second.advance(21), Err(Beyond));
    assert_eq!(second.bytes().len(), 20);
    assert_eq!(second.advance(20), Ok(()));
    assert!(second.bytes().is_empty());

    // Exchanged for a buffer held whole, and back: each holder has the other's bytes as they lie, the
    // loan all of them above the floor.
    let mut whole = arena.whole(last);
    assert_eq!(second.begins(), 24);
    second.exchange(&mut whole);
    assert_eq!((second.begins(), second.bytes()), (0, &[3; 24][..]));
    assert_eq!(whole.bytes()[..5], [2, 2, 2, 2, 9]);
    whole.bytes_mut()[0] = 7;
    assert_eq!(second.bytes(), [3; 24], "no octet of the other");
    whole.bytes_mut()[0] = 2;
    second.exchange(&mut whole);
    assert_eq!(whole.bytes(), [3; 24]);
    assert_eq!(second.bytes()[..5], [2, 2, 2, 2, 9]);

    // What its holder keeps of a buffer goes on loan, and no more.
    let mut kept = first;
    assert_eq!(kept.held.handle.keep(25), Err(Beyond));
    assert_eq!(kept.held.handle.keep(5), Ok(()));
    assert_eq!(kept.held.handle.keep(6), Err(Beyond));
    let first = kept;
    assert_eq!(first.bytes(), [1; 5]);

    // Dropped in another thread: home, told once, and nobody else's buffer touched.
    assert_eq!((SET.resting(), TOLD.load(Ordering::Relaxed)), (0, 0));
    SET.wait(&Waker::from(Arc::new(Waits)));
    std::thread::spawn(move || drop(second)).join().unwrap();
    assert_eq!((SET.resting(), TOLD.load(Ordering::Relaxed)), (1, 1));
    assert_eq!((first.bytes(), whole.bytes()), (&[1; 5][..], &[3; 24][..]));
    // The whole buffer is back, with what its last holder left.
    let home = SET.pick().unwrap();
    assert_eq!(arena.bytes(&home)[..5], [2, 2, 2, 2, 9]);
    assert_eq!(arena.bytes(&home).len(), 24);
    // Nobody waits any more, so nobody is told.
    drop(first);
    assert_eq!((SET.resting(), TOLD.load(Ordering::Relaxed)), (1, 1));
}
