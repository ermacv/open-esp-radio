//! The shape's values: a field's bounds, extraction and insertion, a placed
//! value and a dictionary's codes.

use super::*;

#[test]
fn fields_are_bounded_to_one_byte() {
    assert!(ByteField::new(0_u8, 7, 0).is_some());
    assert!(ByteField::new(0_u8, 3, 4).is_none());
    assert!(ByteField::new(0_u8, 8, 0).is_none());
}

#[test]
fn extraction_and_placement_follow_the_vendor_leaves() {
    let field = ByteField::new(0_u8, 5, 2).expect("field");
    assert_eq!(field.extract(0b1011_0110), 0b1101);
    let placed = field.place(0b0010).expect("fits");
    assert_eq!(placed.apply(0b1111_1111), 0b1100_1011);
    assert_eq!(placed.value(), 0b0010);
    // A value wider than the field would leak above it in the vendor leaf.
    assert_eq!(field.place(0b1_0000), None);
    let whole = ByteField::new(0_u8, 7, 0).expect("field");
    assert_eq!(whole.place(0xab).expect("fits").apply(0x12), 0xab);
}

#[test]
fn a_value_read_from_its_field_applies_back_to_the_same_lanes() {
    let field = ByteField::new(0_u8, 5, 2).expect("field");
    let read = field.value_in(0b1011_0110);
    assert_eq!(read.value(), 0b1101);
    // Applied to another byte, it replaces the field and keeps the rest.
    assert_eq!(read.apply(0b0000_0001), 0b0011_0101);
    assert_eq!(read.apply(0b1100_0010), 0b1111_0110);
    // A field of the same lanes elsewhere takes it alike.
    let twin = ByteField::new(1_u8, 5, 2).expect("field");
    assert!(field.same_lanes(twin));
    assert!(!field.same_lanes(ByteField::new(1_u8, 5, 1).expect("field")));
}

/// A constant is placed in a const item.
const PLACED: FieldValue<()> = match ByteField::new((), 3, 3) {
    Some(field) => match field.place(1) {
        Some(value) => value,
        None => panic!("one fits a bit"),
    },
    None => panic!("a bit lies in its byte"),
};

#[test]
fn a_constant_placed_at_build_time_sets_its_bit_alone() {
    assert_eq!(PLACED.apply(0), 0b1000);
    assert_eq!(PLACED.apply(0xff), 0xff);
}

#[test]
fn explicit_truncation_preserves_the_existing_byte_input_contract() {
    for lsb in 0..8 {
        for msb in lsb..8 {
            let field = ByteField::new((), msb, lsb).unwrap();
            let mask = (((1_u16 << (msb - lsb + 1)) - 1) << lsb) as u8;
            for sample in 0..=255_u8 {
                for value in 0..=255_u8 {
                    let result = field.insert_truncated(sample, value);
                    assert_eq!(result & !mask, sample & !mask);
                    assert_eq!(
                        u16::from(field.extract(result)),
                        u16::from(value) % (1 << (msb - lsb + 1))
                    );
                    if let Some(checked) = field.place(value) {
                        assert_eq!(checked.apply(sample), result);
                    }
                }
            }
        }
    }
}

#[test]
fn a_field_names_its_bit_range() {
    let field = ByteField::new((), 5, 2).expect("a field of one byte");
    assert_eq!(field.bit_range(), (5, 2));
    assert_eq!(field.place(0b1111).expect("fits").apply(0), 0b0011_1100);
}

#[test]
fn a_placed_value_names_its_field_and_its_register() {
    let field = ByteField::new(0x2a_u8, 5, 2).expect("field");
    let placed = field.place(0b1101).expect("fits");
    assert_eq!(placed.field(), field);
    assert_eq!(placed.address(), 0x2a);
    let read = field.value_in(0b1111_0110);
    assert_eq!(read.field(), field);
    assert_eq!(read.address(), 0x2a);
    // A field of the same lanes in another register is another field.
    let twin = ByteField::new(0x2b_u8, 5, 2).expect("field");
    assert_ne!(twin.place(0b1101).expect("fits"), placed);
}

/// A two-bit dictionary: codes 0 and 2, as a PAC renders one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Rate {
    High,
    Low,
}

impl crate::Dictionary for Rate {
    const WIDTH: u8 = 2;
}

impl Rate {
    const fn code(self) -> crate::Code<Self> {
        match self {
            Self::High => {
                const {
                    match crate::Code::new(0) {
                        Some(code) => code,
                        None => panic!("0 fits two bits"),
                    }
                }
            }
            Self::Low => {
                const {
                    match crate::Code::new(2) {
                        Some(code) => code,
                        None => panic!("2 fits two bits"),
                    }
                }
            }
        }
    }
}

#[test]
fn a_dictionary_s_value_places_in_its_field_without_a_refusal() {
    let field = ByteField::new(0_u8, 3, 2)
        .expect("field")
        .typed::<Rate>()
        .expect("the dictionary is the field's width");
    let low = field.place(Rate::Low.code());
    assert_eq!(low.apply(0b1111_0011), 0b1111_1011);
    assert_eq!(low.value(), 2);
    assert_eq!(field.place(Rate::High.code()).apply(0xff), 0b1111_0011);
}

#[test]
fn a_field_of_another_width_refuses_the_dictionary() {
    assert!(
        ByteField::new(0_u8, 3, 3)
            .expect("field")
            .typed::<Rate>()
            .is_none()
    );
    assert!(
        ByteField::new(0_u8, 4, 2)
            .expect("field")
            .typed::<Rate>()
            .is_none()
    );
}

#[test]
fn a_code_wider_than_its_dictionary_is_refused() {
    assert!(crate::Code::<Rate>::new(3).is_some());
    assert!(crate::Code::<Rate>::new(4).is_none());
}

#[test]
fn a_typed_field_keeps_its_values_on_another_address() {
    let field = ByteField::new(0_u8, 3, 2)
        .expect("field")
        .typed::<Rate>()
        .expect("the dictionary is the field's width");
    let routed: ByteField<u16, Rate> = field.with_address(0x0105_u16);
    assert_eq!(routed.address(), 0x0105);
    assert_eq!(routed.bit_range(), (3, 2));
    assert_eq!(routed.place(Rate::Low.code()).address(), 0x0105);
}

#[test]
fn an_index_is_the_address_of_a_field_reached_by_index() {
    let field = ByteField::new(ByteIndex::new(2), 2, 0).expect("field");
    let placed = field.place(5).expect("fits");
    assert_eq!(placed.address().get(), 2);
    assert_eq!(placed.apply(0xf8), 0xfd);
}

/// A seven-bit dictionary: the widest a shift below eight bits checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Seven;

impl crate::Dictionary for Seven {
    const WIDTH: u8 = 7;
}

/// An eight-bit dictionary: every byte fits, so no shift is checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Eight;

impl crate::Dictionary for Eight {
    const WIDTH: u8 = 8;
}

#[test]
fn a_seven_bit_dictionary_refuses_a_code_of_eight_bits_and_an_eight_bit_one_takes_every_byte() {
    assert_eq!(crate::Code::<Seven>::new(0x7f).map(Code::get), Some(0x7f));
    assert!(crate::Code::<Seven>::new(0x80).is_none());
    assert!(crate::Code::<Seven>::new(0xff).is_none());
    assert_eq!(crate::Code::<Eight>::new(0xff).map(Code::get), Some(0xff));
    assert_eq!(crate::Code::<Eight>::new(0x80).map(Code::get), Some(0x80));
}
