//! The powers of the MAC's own frames.

use oer_portable_values_bounded::{Index, bits::U32};

use super::{
    PartialRu, TX_POWER_ENTRY_COUNT, TxPowerEntry, TxPowerIndex, TxPowerPair, TxPowerTable,
};
use crate::mac::tests::{Registers, same};

/// The table whose entry `at` has the primary index `primary(at)`.
fn table(primary: impl Fn(i8) -> i8) -> TxPowerTable {
    let mut at = 0;
    TxPowerTable::new([(); TX_POWER_ENTRY_COUNT].map(|()| {
        let pair = TxPowerPair {
            primary: TxPowerIndex::new(primary(at)),
            // Nothing of the cold start takes it.
            alternate: TxPowerIndex::new(-1),
        };
        at += 1;
        pair
    }))
}

/// One edge of an RU's six bits: its word, and its place there.
fn ru(mac: &mut Registers<'_>, word: usize, place: u32, value: u32) {
    let value = U32::new(value).expect("six bits");
    let word = Index::new(word).expect("a word of the three");
    mac.words.modify_tb_ru_power(word, |w| {
        match place {
            0 => w.set_power_0(value),
            1 => w.set_power_1(value),
            2 => w.set_power_2(value),
            3 => w.set_power_3(value),
            4 => w.set_power_4(value),
            _ => panic!("five to a word"),
        };
    });
}

fn tail(mac: &mut Registers<'_>, value: u32) {
    mac.words.modify_tb_ru_power_tail(|w| {
        w.set_power_index(U32::new(value).expect("six bits"));
    });
}

/// The start's edges: the answers by rate, ten responses, the answers by RU.
fn cold(
    mac: &mut Registers<'_>,
    by_rate: [u32; 10],
    responses: [(u32, u32, u32); 10],
    [tones_26, tones_52, tones_106, tones_242]: [u32; 4],
) {
    for (at, value) in by_rate.into_iter().enumerate() {
        let value = U32::new(value).expect("six bits");
        mac.words
            .modify_tb_power(Index::new(at / 4).expect("three words"), |w| {
                match at % 4 {
                    0 => w.set_power_0(value),
                    1 => w.set_power_1(value),
                    2 => w.set_power_2(value),
                    _ => w.set_power_3(value),
                };
            });
    }
    for (word, (format, rate, power)) in Index::every().zip(responses) {
        mac.words.modify_immediate_response(word, |w| {
            w.set_sig_mode(U32::new(format).expect("two bits"));
        });
        mac.words.modify_immediate_response(word, |w| {
            w.set_rate_index(U32::new(rate).expect("six bits"));
        });
        mac.words.modify_immediate_response(word, |w| {
            w.set_power_index(U32::new(power).expect("six bits"));
        });
    }
    for at in 0..15 {
        let value = match at {
            0..9 => tones_26,
            9..13 => tones_52,
            _ => tones_106,
        };
        ru(mac, at / 5, (at % 5) as u32, value);
    }
    tail(mac, tones_242);
}

/// SOURCE(esp32s31): `BLOB_LIBPP_HAL_TX_POWER_INIT`, `hal_init_imrsp_power`: each word's
/// format, its rate, and the power of the rate it looks up (rates 0, 0, 5, 11,
/// 10, 9, 16, 17, 18, 18).
#[test]
fn the_start_fills_each_power_from_its_rate() {
    same(
        |mac| mac.init_transmit_power(&table(|at| 20 + at)),
        |mac| {
            cold(
                mac,
                [36, 37, 38, 39, 40, 41, 42, 43, 44, 45],
                [
                    (0, 0x00, 20),
                    (0, 0x01, 20),
                    (0, 0x05, 25),
                    (0, 0x0b, 31),
                    (0, 0x0a, 30),
                    (0, 0x09, 29),
                    (2, 0x10, 36),
                    (2, 0x11, 37),
                    (2, 0x12, 38),
                    (2, 0x12, 38),
                ],
                [26, 29, 32, 36],
            );
        },
    );
}

/// An index below an RU's step leaves it zero; a negative one is the vendor's
/// byte above 127, whose low six bits the field keeps.
#[test]
fn an_ru_s_power_is_what_its_byte_has_above_its_step() {
    for (primary, by_rate, by_ru) in [
        (5, 5, [0, 0, 1, 5]),
        (4, 4, [0, 0, 0, 4]),
        (10, 10, [0, 3, 6, 10]),
        // 0xfb: 251 less 10, 7 and 4, each modulo 64.
        (-5, 59, [49, 52, 55, 59]),
        // 0x80: 128 less 10, 7 and 4, each modulo 64.
        (-128, 0, [54, 57, 60, 0]),
    ] {
        same(
            |mac| mac.init_transmit_power(&table(|_| primary)),
            |mac| {
                cold(
                    mac,
                    [by_rate; 10],
                    [
                        (0, 0x00),
                        (0, 0x01),
                        (0, 0x05),
                        (0, 0x0b),
                        (0, 0x0a),
                        (0, 0x09),
                        (2, 0x10),
                        (2, 0x11),
                        (2, 0x12),
                        (2, 0x12),
                    ]
                    .map(|(format, rate)| (format, rate, by_rate)),
                    by_ru,
                );
            },
        );
    }
}

/// SOURCE(esp32s31): complete `hal_mac_set_tb_max_pwr`, its two jump tables.
#[test]
fn an_ru_s_power_goes_to_its_encoding_s_own_field() {
    const POWER: TxPowerIndex = TxPowerIndex::new(0x2b);
    let places = (0..=8).chain(37..=40).chain([53, 54]).zip(0..);
    for (encoding, at) in places {
        let of = PartialRu::from_trigger_encoding(encoding).expect("an RU of 20 MHz");
        same(
            |mac| mac.set_partial_ru_power(of, POWER),
            |mac| ru(mac, at / 5, (at % 5) as u32, 0x2b),
        );
    }
    let whole = PartialRu::from_trigger_encoding(61).expect("the RU of 20 MHz");
    assert_eq!(whole, PartialRu::Tones242);
    same(
        |mac| mac.set_partial_ru_power(whole, POWER),
        |mac| tail(mac, 0x2b),
    );
    for encoding in 0..=u8::MAX {
        assert_eq!(
            PartialRu::from_trigger_encoding(encoding).is_some(),
            matches!(encoding, 0..=8 | 37..=40 | 53 | 54 | 61),
            "{encoding}"
        );
    }
}

#[test]
fn a_rate_s_entry_is_its_code_s_or_its_mcs_s() {
    let powers = table(|at| at);
    let at = |entry| powers.at(entry);
    assert_eq!(
        at(TxPowerEntry::of_legacy(Index::constant::<15>())),
        TxPowerPair {
            primary: TxPowerIndex::new(15),
            alternate: TxPowerIndex::new(-1)
        }
    );
    assert_eq!(
        at(TxPowerEntry::of_mcs(Index::constant::<0>()))
            .primary
            .get(),
        16
    );
    assert_eq!(
        at(TxPowerEntry::of_mcs(Index::constant::<9>()))
            .primary
            .get(),
        25
    );
    for (entry, place) in TxPowerEntry::every().into_iter().zip(0..) {
        assert_eq!(entry.index().get(), place);
        assert_eq!(at(entry).primary.get(), entry.index().to_u8().cast_signed());
    }
}
