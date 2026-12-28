extern crate std;

use super::*;
use crate::arena::{Arena, Released};
use oer_portable_memory_placement::{OfOneTest, Own};

use crate::arena::tests::Wh;

/// A buffer held whole has every byte above the floor, whatever span its handle had, and no byte of
/// another buffer; the hardware is told where those bytes begin.
#[test]
fn a_buffer_held_whole_is_its_holders_from_the_floor_to_its_end() {
    let (arena, fresh) = Arena::<Wh, 96>::claim(Own::right());
    let mut fresh = fresh.into_iter();
    let first = fresh.next().unwrap();
    // As the ring gives one back: the span of a short frame.
    let (index, lent_at) = arena.lend(first);
    #[expect(unsafe_code, reason = "the test is the hardware, which wrote nothing")]
    // SAFETY: the buffer was lent once, just now, and nothing writes it.
    let released = unsafe { Released::assume(index, Span::fixed::<12, 4>()) };
    let first = arena.reclaim(released);
    assert_eq!(arena.bytes(&first).len(), 4);
    let mut first = arena.whole(first);
    let second = arena.whole(fresh.next().unwrap());
    first.bytes_mut().fill(7);
    assert_eq!(first.bytes(), [7; Wh::SIZE - Wh::FLOOR]);
    assert_eq!(second.bytes(), [0; Wh::SIZE - Wh::FLOOR]);
    // Below the floor nothing was written.
    let lent = arena.read_at(&first).get();
    assert_eq!(lent, lent_at.get() + 8);
    assert_eq!(arena.read_at(&second).get(), lent + 32);
}
