use core::cell::Cell;

use super::Ground;
use crate::Occupied;

/// Tells the last word it held as it goes. Its octets have padding.
struct Told<'t> {
    first: u8,
    word: u32,
    to: &'t Cell<u32>,
}

impl Drop for Told<'_> {
    fn drop(&mut self) {
        self.to.set(self.word + u32::from(self.first));
    }
}

/// Another type, as large as the ground.
type Whole = [u64; 4];

#[test]
fn two_values_of_two_types_lie_on_one_ground_one_after_the_other() {
    let mut ground = Ground::<32>::new();
    for run in 1..=2 {
        // Its lifetime is the run's: no static names it.
        let told = Cell::new(0);
        let mut first = Occupied::fill(
            ground.lay(),
            Told {
                first: 1,
                word: run,
                to: &told,
            },
        );
        first.word += 10;
        assert_eq!(told.get(), 0);
        drop(first);
        assert_eq!(told.get(), run + 11, "the first went before the second lay");
        let second = Occupied::fill(ground.lay::<Whole>(), [u64::from(run); 4]);
        assert_eq!(*second, [u64::from(run); 4]);
    }
}

#[test]
fn a_grounds_place_is_aligned_for_what_lies_there() {
    #[repr(align(16))]
    struct Aligned(u8);
    let mut grounds = [const { Ground::<16>::new() }; 2];
    for ground in &mut grounds {
        let lain = Occupied::fill(ground.lay(), Aligned(7));
        assert_eq!((&raw const *lain).addr() % 16, 0);
        assert_eq!(lain.0, 7);
    }
}
