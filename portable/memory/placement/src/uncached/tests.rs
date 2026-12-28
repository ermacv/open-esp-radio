use super::*;
use crate::zeroed::zeroed;

#[test]
fn a_value_is_laid_on_an_uncached_ground_again_and_again() {
    let mut ground = Ground::<8>::new();
    let mut place = Uncached::host(&mut ground);
    for value in [3_u32, 5] {
        let laid = place.again().lay::<u32>().into_mut();
        assert_eq!(*laid.write(value), value);
    }
}

#[test]
fn what_is_written_through_the_borrow_stays_in_its_place() {
    let mut value: [u32; 2] = zeroed();
    let mut borrow = Uncached::host(&mut value);
    borrow[1] = 7;
    assert_eq!(*borrow, [0, 7]);
    assert_eq!(*borrow.into_mut(), [0, 7]);
}
