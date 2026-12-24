use super::{Index, IndexError};

#[test]
fn an_index_outside_its_array_is_an_error() {
    assert_eq!(Index::<4>::new(4), Err(IndexError { index: 4, count: 4 }));
    assert_eq!(
        Index::<4>::new(usize::MAX),
        Err(IndexError {
            index: usize::MAX,
            count: 4
        })
    );
    assert_eq!(Index::<4>::constant::<3>().get(), 3);
    assert_eq!(Index::<4>::new(3).map(Index::get), Ok(3));
}

#[test]
fn every_byte_is_a_number_below_two_hundred_fifty_six() {
    assert_eq!(Index::<256>::from_byte(0xab).get(), 0xab);
    assert_eq!(Index::<300>::from_byte(u8::MAX).get(), 255);
}

#[test]
fn a_number_is_its_byte_and_its_word_whole() {
    assert_eq!(Index::<256>::constant::<255>().to_u8(), 255);
    assert_eq!(Index::<16>::constant::<9>().to_u8(), 9);
    assert_eq!(Index::<300>::constant::<299>().to_u32(), 299);
    assert_eq!(Index::<4>::new(3).map(Index::to_u32), Ok(3));
}

#[test]
fn every_index_is_its_position() {
    assert_eq!(Index::<3>::array().map(Index::get), [0, 1, 2]);
    assert_eq!(Index::<0>::array(), []);
    assert!(Index::<3>::every().eq(Index::array()));
    assert!(Index::<3>::every().rev().map(Index::get).eq([2, 1, 0]));
    assert_eq!(Index::<3>::every().len(), 3);
    assert_eq!(Index::<0>::every().next(), None);
}

#[test]
fn a_word_s_ones_are_counted_whole() {
    assert_eq!(Index::<65>::ones(0).get(), 0);
    assert_eq!(Index::<65>::ones(0b1011).get(), 3);
    assert_eq!(Index::<65>::ones(u64::MAX).get(), 64);
}

#[test]
fn a_number_below_its_bound_is_its_whole_word() {
    assert_eq!(
        Index::<{ 1 << 16 }>::new(0xfedc).map(Index::to_u16),
        Ok(0xfedc)
    );
    assert_eq!(Index::<256>::new(0xab).map(Index::to_u16), Ok(0xab));
}

#[test]
fn a_run_of_ones_is_counted_from_the_lowest_bit() {
    assert_eq!(Index::<65>::trailing_ones(0b1010).get(), 0);
    assert_eq!(Index::<65>::trailing_ones(0b1011).get(), 2);
    assert_eq!(Index::<65>::trailing_ones(u64::MAX).get(), 64);
    assert_eq!(Index::<129>::trailing_zeros(1).get(), 0);
    assert_eq!(Index::<129>::trailing_zeros(0b1000).get(), 3);
    assert_eq!(Index::<129>::trailing_zeros(1 << 127).get(), 127);
    assert_eq!(Index::<129>::trailing_zeros(0).get(), 128);
}

#[test]
fn a_residue_is_below_its_modulus() {
    assert_eq!(Index::<64>::residue(63).get(), 63);
    assert_eq!(Index::<64>::residue(64).get(), 0);
    assert_eq!(Index::<3>::residue(usize::MAX).get(), usize::MAX % 3);
}

#[test]
fn a_walk_visits_every_entry_once_and_ends() {
    let table = [10, 20, 30];
    let mut walked = [(usize::MAX, 0); 4];
    let mut count = 0;
    let mut position = Some(Index::<3>::FIRST);
    while let Some(at) = position {
        walked[count] = (at.get(), at.read(&table));
        count += 1;
        position = at.next();
    }
    assert_eq!(count, 3);
    assert_eq!(walked[..3], [(0, 10), (1, 20), (2, 30)]);
}

#[test]
fn a_position_walks_back_and_clamps_at_the_end() {
    let last = Index::<3>::clamped(9);
    assert_eq!(last.get(), 2);
    assert_eq!(last.previous().map(Index::get), Some(1));
    assert_eq!(Index::<3>::FIRST.previous(), None);
    assert_eq!(Index::<3>::clamped(1).get(), 1);
    assert_eq!(Index::<3>::try_from_byte(3), None);
}

#[test]
fn a_slot_writes_the_entry_at_its_position() {
    let mut table = [0; 2];
    let second = Index::<2>::FIRST.next().expect("a second entry");
    *second.slot(&mut table) = 7;
    assert_eq!(table, [0, 7]);
}

#[test]
fn every_index_reads_and_writes_its_own_entry_in_a_table_of_a_power_of_two() {
    let mut table: [usize; 8] = core::array::from_fn(|n| 100 + n);
    for index in Index::<8>::every() {
        assert_eq!(index.read(&table), 100 + index.get());
        *index.slot(&mut table) = index.get();
    }
    assert_eq!(table, [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn every_index_reads_and_writes_its_own_entry_in_a_table_of_another_size() {
    let mut table: [usize; 5] = core::array::from_fn(|n| 100 + n);
    for index in Index::<5>::every() {
        assert_eq!(index.read(&table), 100 + index.get());
        *index.slot(&mut table) = index.get();
    }
    assert_eq!(table, [0, 1, 2, 3, 4]);
}

#[test]
fn the_walk_ends_at_both_ends_of_the_bound() {
    let last = Index::<5>::clamped(usize::MAX);
    assert_eq!(last.get(), 4);
    assert_eq!(last.next(), None);
    assert_eq!(Index::<5>::FIRST.previous(), None);
    assert_eq!(Index::<1>::FIRST.next(), None);
    assert_eq!(Index::<256>::clamped(255).next(), None);
    assert_eq!(Index::<5>::try_from_byte(4).map(Index::get), Some(4));
    assert_eq!(Index::<4>::constant::<3>().widen::<8>().get(), 3);
    assert_eq!(Index::<32>::constant::<31>().coarse::<8>().get(), 7);
    assert_eq!(Index::<32>::constant::<4>().coarse::<16>().get(), 2);
}

#[test]
fn positions_wrap_and_keep_their_distance() {
    assert!(Index::<16>::new(16).is_err());
    for start in 0..16 {
        let index = Index::<16>::new(start).expect("below the bound");
        assert_eq!(index.retreat().advance(1), index);
        for distance in 0..=40 {
            let end = index.advance(distance);
            assert_eq!(end.get(), (start + distance) % 16);
            assert_eq!(index.distance_to(end), distance % 16);
        }
    }
    let last = Index::<{ usize::MAX }>::new(usize::MAX - 1).expect("below the bound");
    assert_eq!(last.advance(2).get(), 1);
}

#[test]
fn a_number_whose_width_spans_the_bound_names_its_own_index() {
    use crate::bits::U32;
    for value in 0..32 {
        let number = U32::<5>::new(value).unwrap();
        assert_eq!(Index::<32>::of_number(number).get(), value as usize);
    }
    assert_eq!(Index::<2>::of_number(U32::<1>::ONES).get(), 1);
    assert_eq!(Index::<256>::of_number(U32::<8>::ONES).get(), 255);
}
