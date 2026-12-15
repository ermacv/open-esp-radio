use super::*;

type At = Address<Image>;

#[test]
fn an_address_less_an_earlier_one_is_the_offset_between_them() {
    let start = At::new(0x4000_0100);
    let at = At::new(0x4000_0106);
    assert_eq!(at.checked_sub(start).map(Offset::get), Some(6));
    assert_eq!(at.checked_sub(at).map(Offset::get), Some(0));
    // A distance is not negative.
    assert_eq!(start.checked_sub(at), None);
}

#[test]
fn an_address_and_an_offset_is_an_address_within_the_space() {
    let start = At::new(0x4000_0100);
    let next = start.checked_add(Offset::WORD);
    assert_eq!(next, Some(At::new(0x4000_0104)));
    assert_eq!(
        start.checked_add(Offset::new(2)),
        Some(At::new(0x4000_0102))
    );
    // Past 2^32 there is no address.
    assert_eq!(At::new(u32::MAX).checked_add(Offset::new(2)), None);
    assert_eq!(
        At::new(u32::MAX - 1).checked_add(Offset::new(2)),
        None,
        "u32::MAX - 1 + 2 passes the space"
    );
    assert_eq!(
        At::new(u32::MAX - 1).checked_add(Offset::of_field("test", 1).unwrap()),
        Some(At::new(u32::MAX))
    );
}

#[test]
fn a_walk_and_its_offset_agree() {
    let start = At::new(0x100);
    let mut at = start;
    for length in [4, 2, 2, 4] {
        at = at.checked_add(Offset::new(length)).unwrap();
    }
    assert_eq!(at.checked_sub(start).map(Offset::get), Some(12));
}

#[test]
fn a_file_s_field_beyond_32_bits_is_refused_at_its_reader() {
    assert_eq!(
        At::of_field("st_value", 0x1_0000_0000),
        Err(Wider {
            field: "st_value",
            value: 0x1_0000_0000
        })
    );
    assert_eq!(
        At::of_field("st_value", u64::from(u32::MAX)).map(At::get),
        Ok(u32::MAX)
    );
    assert_eq!(
        Offset::of_field("r_offset", 0x1_0000_0000),
        Err(Wider {
            field: "r_offset",
            value: 0x1_0000_0000
        })
    );
    assert_eq!(Offset::of_field("r_offset", 6).map(Offset::get), Ok(6));
}

#[test]
fn addresses_compare_by_their_position_and_print_as_hex() {
    let mut set = std::collections::BTreeSet::new();
    set.insert(At::new(0x20));
    set.insert(At::new(0x10));
    set.insert(At::new(0x20));
    assert_eq!(
        set.into_iter().map(At::get).collect::<Vec<_>>(),
        [0x10, 0x20]
    );
    assert_eq!(format!("{:?}", At::new(0x40)), "0x00000040");
    assert_eq!(format!("{:#x}", At::new(0x40)), "0x40");
}

#[test]
fn an_address_less_an_offset_is_an_earlier_address_within_the_space() {
    let six = At::new(0x4000_0106)
        .checked_sub(At::new(0x4000_0100))
        .expect("an offset");
    assert_eq!(
        At::new(0x4000_0106).checked_sub_offset(six),
        Some(At::new(0x4000_0100))
    );
    assert_eq!(At::new(6).checked_sub_offset(six), Some(At::new(0)));
    // Before 0 there is no address.
    assert_eq!(At::new(5).checked_sub_offset(six), None);
}

#[test]
fn extents_add_subtract_and_multiply_within_32_bits() {
    let at = Offset::new;
    assert_eq!(at(16).checked_add(at(32)), Some(at(48)));
    assert_eq!(at(u32::MAX).checked_add(at(0)), Some(at(u32::MAX)));
    assert_eq!(at(u32::MAX).checked_add(at(1)), None);
    assert_eq!(at(48).checked_sub(at(16)), Some(at(32)));
    assert_eq!(at(16).checked_sub(at(16)), Some(at(0)));
    // A guard larger than its stack leaves no stack, not an empty one.
    assert_eq!(at(16).checked_sub(at(17)), None);
    assert_eq!(at(48).checked_mul(3), Some(at(144)));
    assert_eq!(at(48).checked_mul(0), Some(at(0)));
    assert_eq!(at(0x8000_0000).checked_mul(2), None);
}

#[test]
fn a_displacement_is_signed_bytes_and_orders_by_them() {
    assert_eq!(Displacement::new(-8).get(), -8);
    assert!(Displacement::new(-8) < Displacement::new(0));
    assert!(Displacement::new(0) < Displacement::new(212));
}

#[test]
fn an_address_displaced_either_way_stays_within_the_space() {
    let at = Address::<Image>::new(0x100);
    assert_eq!(
        at.checked_offset_by(Displacement::new(8)),
        Some(Address::new(0x108))
    );
    assert_eq!(
        at.checked_offset_by(Displacement::new(-8)),
        Some(Address::new(0xf8))
    );
    assert_eq!(at.checked_offset_by(Displacement::new(-0x101)), None);
    assert_eq!(
        Address::<Image>::new(u32::MAX).checked_offset_by(Displacement::new(1)),
        None
    );
    assert_eq!(
        Address::<Image>::new(u32::MAX).checked_offset_by(Displacement::new(-1)),
        Some(Address::new(u32::MAX - 1))
    );
}

#[test]
fn an_extent_less_a_larger_one_is_nothing_left() {
    assert_eq!(
        Offset::new(8).saturating_sub(Offset::new(3)),
        Offset::new(5)
    );
    assert_eq!(
        Offset::new(3).saturating_sub(Offset::new(8)),
        Offset::new(0)
    );
}

#[test]
fn a_host_usize_is_an_address_or_an_offset_only_within_32_bits() {
    assert_eq!(
        Address::<Image>::of_usize(0x6000_1000),
        Some(Address::new(0x6000_1000))
    );
    assert_eq!(
        Address::<Image>::of_usize(0xffff_ffff),
        Some(Address::new(u32::MAX))
    );
    assert_eq!(Address::<Image>::of_usize(0x1_0000_0000), None);
    assert_eq!(Address::<Image>::of_usize(0x8000_0000_0000_0000), None);
    assert_eq!(Offset::of_usize(0x40), Some(Offset::new(0x40)));
    assert_eq!(Offset::of_usize(0x1_0000_0004), None);
}
