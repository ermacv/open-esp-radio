extern crate std;

use super::*;

/// A length up to its maximum is admitted, the maximum included; past it
/// the refusal keeps the length and the maximum.
#[test]
fn lengths_accept_zero_and_the_maximum_and_keep_a_refused_length() {
    assert_eq!(Length::<8>::new(0), Ok(Length::ZERO));
    assert_eq!(Length::<8>::new(8), Ok(Length::constant::<8>()));
    assert_eq!(
        Length::<8>::new(9),
        Err(LengthError {
            length: 9,
            maximum: 8
        })
    );
    assert_eq!(Length::<0>::new(0), Ok(Length::constant::<0>()));
    assert!(Length::<5>::new(usize::MAX).is_err());
}

#[test]
fn a_prefix_is_exactly_the_admitted_items() {
    let bytes = [0, 1, 2, 3, 4];
    for length in 0..=bytes.len() {
        let admitted = Length::new(length).unwrap();
        assert_eq!(admitted.prefix(&bytes), &bytes[..length]);
        assert_eq!(admitted.get(), length);
        let mut destination = [0xa5; 5];
        admitted
            .prefix_mut(&mut destination)
            .copy_from_slice(&bytes[..length]);
        assert_eq!(&destination[..length], &bytes[..length]);
        assert_eq!(&destination[length..], &[0xa5; 5][length..]);
    }
    assert_eq!(Length::<0>::ZERO.prefix::<u8>(&[]), &[]);
}

/// A prefix of any items, not only octets, is its admitted length.
#[test]
fn a_prefix_of_items_is_its_admitted_length() {
    let mut items = [10_u16, 20, 30, 40];
    let prefix = Length::<4>::new(2).unwrap();
    assert_eq!(prefix.prefix(&items), &[10, 20]);
    prefix.prefix_mut(&mut items)[1] = 21;
    assert_eq!(items, [10, 21, 30, 40]);
}

/// A length shifted past a fixed head keeps its length plus the head's, in
/// the larger array, whatever its length within its maximum.
#[test]
fn a_length_after_a_head_is_its_length_plus_the_head() {
    for length in 0..=4 {
        let prefix = Length::<4>::new(length).unwrap();
        assert_eq!(prefix.after::<3, 7>().get(), length + 3);
        assert_eq!(prefix.after::<3, 9>().get(), length + 3);
    }
}

#[test]
fn a_length_is_its_16_and_8_bit_count() {
    for length in [0, 1, 255, 256, 4095] {
        let prefix = Length::<4095>::new(length).unwrap();
        assert_eq!(usize::from(prefix.to_u16()), length);
    }
    assert_eq!(Length::<65535>::new(65535).unwrap().to_u16(), u16::MAX);
    for length in [0, 1, 2, 254, 255] {
        let admitted = Length::<255>::new(length).unwrap();
        assert_eq!(usize::from(admitted.to_u8()), length);
    }
    assert_eq!(Length::<3>::constant::<3>().to_u8(), 3);
}

#[test]
fn a_length_is_its_32_bit_count() {
    for length in [0, 1, 0xffff, 0x1_0000, 0x0400_0000] {
        let admitted = Length::<0x0400_0000>::new(length).unwrap();
        assert_eq!(usize::try_from(admitted.to_u32()).unwrap(), length);
    }
    assert_eq!(
        Length::<{ u32::MAX as usize }>::new(u32::MAX as usize)
            .unwrap()
            .to_u32(),
        u32::MAX
    );
}

/// A count goes up to its maximum and down to zero, and no further.
#[test]
fn a_count_moves_within_zero_and_its_maximum() {
    let one = Length::<2>::ZERO.increment();
    assert_eq!(one.get(), 1);
    assert_eq!(one.increment().get(), 2);
    assert_eq!(one.increment().increment().get(), 2);
    assert_eq!(one.decrement().get(), 0);
    assert_eq!(Length::<2>::ZERO.decrement().get(), 0);
}

/// A length less another of any maximum stops at zero.
#[test]
fn a_length_less_another_stops_at_zero() {
    let five = Length::<8>::constant::<5>();
    assert_eq!(five.less(Length::<64>::constant::<2>()).get(), 3);
    assert_eq!(five.less(Length::<64>::constant::<5>()).get(), 0);
    assert_eq!(five.less(Length::<64>::constant::<9>()).get(), 0);
}

#[test]
fn a_length_past_its_maximum_is_clamped_to_it() {
    for (length, expected) in [(0, 0), (3, 3), (4, 4), (5, 4), (usize::MAX, 4)] {
        assert_eq!(Length::<4>::clamped(length).get(), expected);
    }
}
