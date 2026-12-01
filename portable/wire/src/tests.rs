extern crate std;

use std::vec::Vec;

use crate::{Error, Reader, Writer};

crate::bitfield! {
    enum Kind: u8 { Data = 2, Management = 0 }
}
crate::bitfield! {
    struct Little[2] (little) {
        fragment, with_fragment: u8 = 0..4;
        sequence, with_sequence: u16 = 4..16;
    }
}
crate::bitfield! {
    struct Big[2] (big) {
        prefix, with_prefix: u8 = 0..4;
        value, with_value: u16 = 4..15;
        flag, with_flag: bool = 15..16;
    }
}
crate::bitfield! {
    struct Control[1] (little) {
        kind, with_kind: [Kind] = 2..4;
    }
}
crate::bitfield! {
    struct Full[8] (little) { value, with_value: u64 = 0..64; }
}

#[test]
fn sequence_control_round_trip_and_rejection_preserve_fragment() {
    // SOURCE: IEEE Std 802.11-2020, 9.2.4.4 (Sequence Control field).
    let original = Little::from_bytes([0x5d, 0xa3]);
    assert_eq!(original.sequence(), 0xa35);
    assert_eq!(original.fragment(), 13);
    for sequence in 0..4096 {
        let changed = original
            .with_sequence(sequence)
            .expect("twelve-bit sequence");
        assert_eq!(changed.sequence(), sequence);
        assert_eq!(changed.fragment(), 13);
        assert_eq!(changed.with_fragment(9).expect("fragment").fragment(), 9);
    }
    assert_eq!(original.with_sequence(4096), Err(Error::ValueOutOfRange));
    assert_eq!(original.with_fragment(16), Err(Error::ValueOutOfRange));
    assert_eq!(original.to_bytes(), [0x5d, 0xa3]);
}

#[test]
fn byte_order_boolean_and_full_width_fields_round_trip() {
    let original = Big::from_bytes([0xb4, 0x5a]);
    assert_eq!(original.prefix(), 10);
    assert!(original.flag());
    for value in 0..2048 {
        let changed = original.with_value(value).expect("eleven bits");
        assert_eq!(Big::from_bytes(changed.to_bytes()).value(), value);
        assert_eq!(changed.prefix(), 10);
        assert!(!changed.with_flag(false).flag());
        assert_eq!(changed.with_prefix(3).expect("prefix").prefix(), 3);
    }
    assert!(original.with_value(2048).is_err());
    assert_eq!(
        Full::from_bytes([0; 8])
            .with_value(u64::MAX)
            .map(|field| Full::from_bytes(field.to_bytes()))
            .expect("full width")
            .value(),
        u64::MAX
    );
}

#[test]
fn unknown_enum_values_survive_and_cannot_escape_the_field() {
    for byte in 0..=u8::MAX {
        let original = Control::from_bytes([byte]);
        assert_eq!(
            original
                .with_kind(original.kind())
                .map(|field| field.to_bytes()),
            Ok(original.to_bytes())
        );
    }
    assert_eq!(Control::from_bytes([12]).kind(), Kind::Reserved(3));
    assert!(
        Control::from_bytes([0])
            .with_kind(Kind::Reserved(4))
            .is_err()
    );
}

#[test]
fn cursors_do_not_advance_or_write_on_failure() {
    let mut reader = Reader::new(&[1, 2, 3]);
    assert!(reader.array::<4>().is_err());
    assert!(reader.take(usize::MAX).is_err());
    assert_eq!(reader.u16_le(), Ok(513));
    assert_eq!(reader.u8(), Ok(3));
    assert!(reader.is_empty());
    assert_eq!(reader.take(0), Ok([].as_slice()));
    assert!(reader.u8().is_err());
    let mut bytes = [0xa5; 5];
    let mut writer = Writer::new(&mut bytes);
    assert!(writer.write(&[0; 6]).is_err());
    assert_eq!(writer.written(), 0);
    writer.u16_be(0x1234).expect("capacity");
    assert!(writer.write(&[0; 4]).is_err());
    assert_eq!(writer.remaining(), 3);
    writer.u8(9).expect("capacity");
    writer.u16_le(0x5678).expect("capacity");
    assert_eq!(writer.written(), 5);
    assert_eq!(bytes, [0x12, 0x34, 9, 0x78, 0x56]);
}

#[test]
fn writer_empty_exact_and_refused_writes_retain_the_unwritten_suffix() {
    let mut bytes = [0xa5; 3];
    let mut writer = Writer::new(&mut bytes);
    assert_eq!(writer.write(&[]), Ok(()));
    assert_eq!((writer.written(), writer.remaining()), (0, 3));
    assert_eq!(writer.write(&[1]), Ok(()));
    assert_eq!(
        writer.write(&[2, 3, 4]),
        Err(Error::Truncated {
            required: 3,
            remaining: 2,
        })
    );
    assert_eq!((writer.written(), writer.remaining()), (1, 2));
    assert_eq!(writer.write(&[]), Ok(()));
    assert_eq!((writer.written(), writer.remaining()), (1, 2));
    assert_eq!(writer.write(&[2, 3]), Ok(()));
    assert_eq!((writer.written(), writer.remaining()), (3, 0));
    assert_eq!(writer.write(&[]), Ok(()));
    assert_eq!(
        writer.write(&[4]),
        Err(Error::Truncated {
            required: 1,
            remaining: 0,
        })
    );
    assert_eq!((writer.written(), writer.remaining()), (3, 0));
    assert_eq!(bytes, [1, 2, 3]);

    let mut empty = [];
    let mut writer = Writer::new(&mut empty);
    assert_eq!(writer.write(&[]), Ok(()));
    assert_eq!((writer.written(), writer.remaining()), (0, 0));
}

#[test]
fn refused_write_preserves_previously_written_and_unwritten_bytes() {
    let mut bytes = [0xa5; 4];
    {
        let mut writer = Writer::new(&mut bytes);
        writer.write(&[1]).unwrap();
        assert_eq!(
            writer.write(&[2, 3, 4, 5]),
            Err(Error::Truncated {
                required: 4,
                remaining: 3,
            })
        );
        assert_eq!((writer.written(), writer.remaining()), (1, 3));
    }
    assert_eq!(bytes, [1, 0xa5, 0xa5, 0xa5]);
}

crate::bitfield! {
    struct Span[9] (little) {
        value, with_value: u64 = 7..71;
    }
}

#[test]
fn a_full_width_field_can_cross_nine_octets() {
    let original = Span::from_bytes([0xa5; 9]);
    for value in [0, 1, 0x0123_4567_89ab_cdef, u64::MAX] {
        let changed = original.with_value(value).expect("full width");
        assert_eq!(changed.value(), value);
        let bytes = changed.to_bytes();
        assert_eq!(bytes[0] % 128, original.to_bytes()[0] % 128);
        assert_eq!(bytes[8] / 128, original.to_bytes()[8] / 128);
        assert_eq!(Reader::new(&bytes).bits::<64>(7), Ok(value));
    }
}

#[test]
fn bit_spans_reject_truncation_and_overflow_without_moving() {
    let bytes = [0x96, 0x35, 0xe2, 0x71];
    let mut reader = Reader::new(&bytes);
    assert_eq!(reader.bits::<8>(4), Ok(0x59));
    assert!(reader.bits::<21>(12).is_err());
    assert!(reader.bits::<1>(usize::MAX).is_err());
    assert_eq!(reader.read::<4>(), Ok(bytes));
    assert_eq!(
        Reader::new(&[]).bits::<1>(0),
        Err(Error::Truncated {
            required: 1,
            remaining: 0
        })
    );
    assert_eq!(Reader::new(&[0x80]).bits::<1>(7), Ok(1));
    assert_eq!(
        Reader::new(&bytes).bits::<1>(usize::MAX - 1),
        Err(Error::Truncated {
            required: usize::MAX / 8 + 1,
            remaining: bytes.len(),
        })
    );
    assert_eq!(
        Reader::new(&bytes).bits::<1>(usize::MAX),
        Err(Error::Truncated {
            required: usize::MAX,
            remaining: bytes.len(),
        })
    );
}

crate::bitfield! {
    struct Views[1] (little) {
        combined, with_combined: u8 = 0..8, view;
        low, with_low: u8 = 0..4;
        high, with_high: u8 = 4..8;
        flag, with_flag: bool = 7..8, view;
    }
}

#[test]
fn explicit_views_alias_fields_before_and_after_them() {
    for raw in 0..=u8::MAX {
        let fields = Views::from_bytes([raw]);
        assert_eq!(fields.combined(), raw);
        assert_eq!(fields.low(), raw % 16);
        assert_eq!(fields.high(), raw / 16);
        assert_eq!(fields.flag(), raw >= 128);
        let low = fields.with_low(3).expect("four-bit value");
        assert_eq!(low.combined(), (raw / 16) * 16 + 3);
        let high = fields.with_high(5).expect("four-bit value");
        assert_eq!(high.combined(), 80 + raw % 16);
        assert_eq!(fields.with_flag(false).high(), fields.high() % 8);
        let written = fields.with_combined(raw).expect("full octet");
        assert_eq!(Views::from_bytes(written.to_bytes()), fields);
    }
}

crate::bitfield! {
    struct Proved[2] (little) {
        fragment, with_fragment: (u8) = 0..4;
        sequence, with_sequence: (u16) = 4..16;
    }
}
crate::bitfield! {
    struct BigSpan[9] (big) { value, with_value: u64 = 7..71; }
}

#[test]
fn proved_fields_refuse_bad_input_before_infallible_insertion() {
    assert!(crate::U8::<4>::new(16).is_none());
    assert!(crate::U16::<12>::new(4096).is_none());
    for sequence in 0..4096 {
        let value = Proved::from_bytes([0xa5, 0x5a])
            .with_sequence(crate::U16::new(sequence).unwrap())
            .with_fragment(crate::U8::constant::<13>());
        assert_eq!(
            value
                .with_sequence(value.sequence())
                .with_fragment(value.fragment()),
            value
        );
        assert_eq!(value.sequence().get(), sequence);
        assert_eq!(value.fragment().get(), 13);
        assert_eq!(value.to_bytes(), ((sequence << 4) | 13).to_le_bytes());
    }
}

#[test]
fn owned_prefix_lengths_refuse_overlong_input_and_borrow_exactly() {
    let bytes = [0, 1, 2, 3, 4];
    for length in 0..=bytes.len() {
        let admitted = crate::PrefixLength::new(length).unwrap();
        assert_eq!(admitted.borrow(&bytes), &bytes[..length]);
        assert_eq!(admitted.get(), length);
        let mut destination = [0xa5; 5];
        admitted
            .borrow_mut(&mut destination)
            .copy_from_slice(&bytes[..length]);
        assert_eq!(&destination[..length], &bytes[..length]);
        assert_eq!(&destination[length..], &[0xa5; 5][length..]);
    }
    assert!(crate::PrefixLength::<5>::new(6).is_none());
    assert!(crate::PrefixLength::<5>::new(usize::MAX).is_none());
    assert_eq!(crate::PrefixLength::<0>::ZERO.borrow::<u8>(&[]), &[]);
}

#[test]
fn unaligned_big_endian_fields_retain_reserved_end_bits() {
    for value in [0, 1, 0x0123_4567_89ab_cdef, u64::MAX] {
        let original = BigSpan::from_bytes([0xa5; 9]);
        let changed = original.with_value(value).unwrap();
        assert_eq!(changed.value(), value);
        let mut little = changed.to_bytes();
        little.reverse();
        assert_eq!(Reader::new(&little).bits::<64>(7), Ok(value));
        assert_eq!(changed.to_bytes()[0] & 0x80, 0x80);
        assert_eq!(changed.to_bytes()[8] & 0x7f, 0x25);
    }
}

crate::bitfield! {
    struct Whole32[4] (little) { value, with_value: {u32} = 0..32; }
}
crate::bitfield! {
    struct WholeBigSpan[9] (big) { value, with_value: {u64} = 7..71; }
}

#[test]
fn whole_and_unaligned_fields_read_and_write_without_truncation() {
    let field = Whole32::from_bytes(u32::MAX.to_le_bytes());
    assert_eq!(field.value(), u32::MAX);
    assert_eq!(field.to_bytes(), u32::MAX.to_le_bytes());
    assert_eq!(Whole32::from_bytes([0; 4]).with_value(field.value()), field);
    for raw in [0, 1, 0x0123_4567_89ab_cdef, u64::MAX] {
        let original = WholeBigSpan::from_bytes([0xa5; 9]);
        let changed = original.with_value(raw);
        assert_eq!(changed.value(), raw);
        assert_eq!(changed.with_value(changed.value()), changed);
        assert_eq!(changed.to_bytes()[0] & 0x80, 0x80);
        assert_eq!(changed.to_bytes()[8] & 0x7f, 0x25);
    }
}

crate::bitfield! {
    struct PaddedLittle[12] (little) { value, with_value: {u64} = 15..79; }
}
crate::bitfield! {
    struct PaddedBig[12] (big) { value, with_value: {u64} = 15..79; }
}

#[test]
fn const_fields_skip_whole_octets_and_preserve_surrounding_data() {
    const VALUE: u64 = 0x0123_4567_89ab_cdef;
    const LITTLE: PaddedLittle = PaddedLittle::from_bytes([0xa5; 12]).with_value(VALUE);
    const BIG: PaddedBig = PaddedBig::from_bytes([0xa5; 12]).with_value(VALUE);
    const DECODED: [u64; 2] = [LITTLE.value(), BIG.value()];

    assert_eq!(DECODED, [VALUE; 2]);
    assert_eq!(LITTLE.value(), VALUE);
    assert_eq!(BIG.value(), VALUE);
    // The field is the low 64 bits shifted by 15, retaining both partial
    // boundary octets and the untouched octets outside the field.
    let expected = [
        0xa5, 0xa5, 0xf7, 0xe6, 0xd5, 0xc4, 0xb3, 0xa2, 0x91, 0x80, 0xa5, 0xa5,
    ];
    assert_eq!(LITTLE.to_bytes(), expected);
    let mut big = expected;
    big.reverse();
    assert_eq!(BIG.to_bytes(), big);
}

#[test]
fn aligned_words_keep_every_octet_in_order() {
    let storage = [0x0403_0201_u32, 0x0807_0605, 0x0C0B_0A09, 0x100F_0E0D];
    let bytes: &[u8] = bytemuck::cast_slice(&storage);
    for start in 0..bytes.len() {
        for end in start..=bytes.len() {
            let part = &bytes[start..end];
            let (head, words, tail) = crate::aligned_words(part);
            assert!(head.len() < 4 && tail.len() < 4);
            assert_eq!(head.len() + words.len() * 4 + tail.len(), part.len());
            let rebuilt: Vec<u8> = head
                .iter()
                .copied()
                .chain(words.iter().flat_map(|word| word.to_ne_bytes()))
                .chain(tail.iter().copied())
                .collect();
            assert_eq!(rebuilt, part);
        }
    }
}

#[test]
fn aligned_words_of_nothing_are_nothing() {
    let (head, words, tail) = crate::aligned_words(&[]);
    assert!(head.is_empty() && words.is_empty() && tail.is_empty());
}

#[test]
fn aligned_words_to_write_land_on_every_octet_in_order() {
    for start in 0..16 {
        for end in start..=16 {
            let mut storage = [0_u32; 4];
            let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut storage);
            let part = &mut bytes[start..end];
            let length = part.len();
            let (head, words, tail) = crate::aligned_words_mut(part);
            assert!(head.len() < 4 && tail.len() < 4);
            assert_eq!(head.len() + words.len() * 4 + tail.len(), length);
            let mut next = 1_u8;
            for byte in head.iter_mut() {
                *byte = next;
                next += 1;
            }
            for word in words.iter_mut() {
                *word = u32::from_ne_bytes([next, next + 1, next + 2, next + 3]);
                next += 4;
            }
            for byte in tail.iter_mut() {
                *byte = next;
                next += 1;
            }
            let written: Vec<u8> = bytemuck::cast_slice::<u32, u8>(&storage)[start..end].to_vec();
            let expected: Vec<u8> = (1..=u8::try_from(length).unwrap()).collect();
            assert_eq!(written, expected);
        }
    }
}

crate::bitfield! {
    enum Quarter: u8 [2] { Second = 1, First = 0, Fourth = 3, Third = 2 }
}
crate::bitfield! {
    struct Quarters[1] (little) {
        low, with_low: (Quarter) = 0..2;
        rest, with_rest: u8 = 2..6;
        high, with_high: (Quarter) = 6..8;
    }
}

/// A closed enum's every value decodes to its name and back, whatever the
/// declaration order; its field's setter cannot refuse and keeps the other
/// bits.
#[test]
fn a_closed_enum_field_reads_and_writes_every_value() {
    let names = [
        (0, Quarter::First),
        (1, Quarter::Second),
        (2, Quarter::Third),
        (3, Quarter::Fourth),
    ];
    for (value, name) in names {
        let proved = crate::U8::<2>::new(value).unwrap();
        assert_eq!(Quarter::from_encoding(proved), name);
        assert_eq!(name.encoding(), proved);
        for (high_value, high) in names {
            let written = Quarters::from_bytes([0])
                .with_rest(0b1111)
                .unwrap()
                .with_low(name)
                .with_high(high);
            assert_eq!(
                written.to_bytes(),
                [value | 0b0011_1100 | (high_value << 6)]
            );
            assert_eq!(written.low(), name);
            assert_eq!(written.high(), high);
            assert_eq!(written.rest(), 0b1111);
        }
    }
    assert_eq!(Quarter::BITS, 2);
}

/// A closed enum's declaration check: every value of the width, once.
#[test]
fn a_closed_enum_names_every_value_of_its_width_once() {
    use crate::__private::names_every_value;
    assert!(names_every_value(&[1, 0, 3, 2], 2));
    assert!(names_every_value(&[0, 1], 1));
    // A missing value, one value too many, a repeated and a too-wide one.
    assert!(!names_every_value(&[0, 1, 2], 2));
    assert!(!names_every_value(&[0, 1, 2], 1));
    assert!(!names_every_value(&[0, 0], 1));
    assert!(!names_every_value(&[0, 2], 1));
    // A width no array of names can fill.
    assert!(!names_every_value(&[0, 1], usize::BITS));
    assert!(!names_every_value(&[0, 1], 64));
}

crate::bitfield! {
    struct WholeOctets[5] (little) {
        low, with_low: u8 = 0..4;
        word, with_word: {u16} = 4..20;
        high, with_high: u32 = 20..40;
    }
}

/// A whole field reads and writes every value of its type, each octet it
/// spans, and keeps every other bit of the struct.
#[test]
fn a_whole_field_writes_every_octet_and_keeps_the_rest() {
    for value in [0, 1, 0x00ff, 0xff00, 0x1234, u16::MAX] {
        for around in [[0; 5], [0xff; 5], [0xa5; 5]] {
            let original = WholeOctets::from_bytes(around);
            let written = original.with_word(value);
            assert_eq!(written.word(), value);
            assert_eq!(written.low(), original.low());
            assert_eq!(written.high(), original.high());
            assert_eq!(written.with_word(original.word()), original);
            // Its neighbours' setters keep it.
            let neighbours = written.with_low(0x9).unwrap().with_high(0xabcde).unwrap();
            assert_eq!(neighbours.word(), value);
        }
    }
    let written = WholeOctets::from_bytes([0; 5]).with_word(0xabcd);
    assert_eq!(written.to_bytes(), [0xd0, 0xbc, 0x0a, 0, 0]);
}

/// A prefix shifted past a fixed head keeps its length plus the head's, in
/// the larger array, whatever its length within its bound.
#[test]
fn a_prefix_after_a_head_is_its_length_plus_the_head() {
    for length in 0..=4 {
        let prefix = crate::PrefixLength::<4>::new(length).unwrap();
        assert_eq!(prefix.after::<3, 7>().get(), length + 3);
        assert_eq!(prefix.after::<3, 9>().get(), length + 3);
    }
}

/// A prefix's length as a 16-bit count is its length, up to the bound.
#[test]
fn a_prefix_length_is_its_16_bit_count() {
    for length in [0, 1, 255, 256, 4095] {
        let prefix = crate::PrefixLength::<4095>::new(length).unwrap();
        assert_eq!(usize::from(prefix.to_u16()), length);
    }
    assert_eq!(
        crate::PrefixLength::<65535>::new(65535).unwrap().to_u16(),
        u16::MAX
    );
}

/// A prefix of any items, not only octets, is its admitted length.
#[test]
fn a_prefix_of_items_is_its_admitted_length() {
    let mut items = [10_u16, 20, 30, 40];
    let prefix = crate::PrefixLength::<4>::new(2).unwrap();
    assert_eq!(prefix.borrow(&items), &[10, 20]);
    prefix.borrow_mut(&mut items)[1] = 21;
    assert_eq!(items, [10, 21, 30, 40]);
}

#[test]
fn a_proven_length_and_value_narrow_without_loss_up_to_their_bounds() {
    for length in [0, 1, 2, 254, 255] {
        let admitted = crate::PrefixLength::<255>::new(length).unwrap();
        assert_eq!(usize::from(admitted.to_u8()), length);
    }
    assert_eq!(crate::PrefixLength::<3>::constant::<3>().to_u8(), 3);
    for value in [0, 1, 0x0102_0304, 0xffff_fffe, 0xffff_ffff] {
        let admitted = crate::U64::<32>::new(value).unwrap();
        assert_eq!(u64::from(admitted.to_u32()), value);
    }
    assert_eq!(
        crate::U64::<21>::constant::<0x1f_fffe>().to_u32(),
        0x1f_fffe
    );
}

crate::octet_code! { "oer_portable_wire::tests";
    /// A code of these tests.
    TestCode {
        /// The lowest.
        LOWEST = 0,
        /// The highest.
        HIGHEST = 255,
    }
}

#[test]
fn an_octet_code_is_any_octet_and_its_named_values_are_theirs() {
    for value in 0..=u8::MAX {
        let code = TestCode::new(value);
        assert_eq!(code.value(), value);
        assert_eq!(code == TestCode::LOWEST, value == 0);
        assert_eq!(code == TestCode::HIGHEST, value == 255);
    }
}
