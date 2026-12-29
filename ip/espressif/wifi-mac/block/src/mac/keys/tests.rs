//! The key table and an interface's cipher. The whole words are what the vendor's functions store
//! for the same arguments.

use crate::MacAddress;
use oer_portable_values_bounded::{Index, bits::U32};

use super::{MacCcmpKeyIdentity, MacCryptoInterface, MacInterfaceCipher};
use crate::mac::tests::{Registers, Whole, read, same, stores, whole};
use crate::mac::values::MacKeyEntryIndex;
use crate::registers::{
    dictionaries::{Interface, SppAmsdu},
    entry_key_word_0, entry_key_word_1, entry_key_word_2, entry_key_word_3, entry_key_word_4,
    entry_key_word_5, entry_key_word_6, entry_key_word_7, entry_peer_control, entry_peer_low,
};
use oer_portable_machine_mmio::Fence;
use std::boxed::Box;

const PEER: [u8; 6] = [0x02, 0x91, 0xa2, 0xb3, 0xc4, 0xd5];
const KEY: [u8; 16] = [
    0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe,
];

/// The first six words of an entry.
fn six(mac: &mut Registers<'_>, at: MacKeyEntryIndex, words: [u32; 6]) {
    let [peer_low, control, k0, k1, k2, k3] = words;
    mac.words
        .store_entry_peer_low(at, entry_peer_low::Whole { peer_low });
    let field = |shift: u32| control >> shift;
    let interface = match field(24) & 3 {
        0 => Interface::Station,
        1 => Interface::AccessPoint,
        2 => Interface::Context2,
        _ => Interface::Context3,
    };
    mac.words.store_entry_peer_control(
        at,
        entry_peer_control::Whole {
            peer_high: u16::try_from(control & 0xffff).unwrap(),
            wep104: U32::ZERO,
            bit_17_opaque: U32::ZERO,
            algorithm: U32::new(field(18) & 7).unwrap(),
            direction: U32::new(field(21) & 7).unwrap(),
            interface,
            gcmp_256_bit_key: U32::ZERO,
            logical_index_not_three: U32::new(field(27) & 1).unwrap(),
            bits_28_29_opaque: U32::ZERO,
            logical_key_index: U32::new(field(30)).unwrap(),
        },
    );
    mac.words
        .store_entry_key_word_0(at, entry_key_word_0::Whole { value: k0 });
    mac.words
        .store_entry_key_word_1(at, entry_key_word_1::Whole { value: k1 });
    mac.words
        .store_entry_key_word_2(at, entry_key_word_2::Whole { value: k2 });
    mac.words
        .store_entry_key_word_3(at, entry_key_word_3::Whole { value: k3 });
}

/// An entry's ten words, zero, in their order.
fn zeroed(mac: &mut Registers<'_>, at: MacKeyEntryIndex) {
    six(mac, at, [0; 6]);
    mac.words
        .store_entry_key_word_4(at, entry_key_word_4::Whole { value: 0 });
    mac.words
        .store_entry_key_word_5(at, entry_key_word_5::Whole { value: 0 });
    mac.words
        .store_entry_key_word_6(at, entry_key_word_6::Whole { value: 0 });
    mac.words
        .store_entry_key_word_7(at, entry_key_word_7::Whole { value: 0 });
}

const KEY_WORDS: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x7654_3210, 0xfedc_ba98];

/// The entry is emptied, then written, and valid behind its last word; the interface's cipher comes
/// last. None of the entry's words is read.
#[test]
fn a_key_is_whole_before_its_entry_is_valid() {
    let [k0, k1, k2, k3] = KEY_WORDS;
    same(
        |mac| {
            mac.install_ccmp_entry(
                MacCryptoInterface::Station,
                Index::constant::<4>(),
                MacCcmpKeyIdentity::Pairwise {
                    peer: MacAddress::new(PEER),
                },
                &KEY,
                MacInterfaceCipher::Ccmp(SppAmsdu::Unauthenticated),
            );
        },
        |mac| {
            let at = Index::constant::<4>();
            zeroed(mac, at);
            six(mac, at, [0xb3a2_9102, 0x086c_d5c4, k0, k1, k2, k3]);
            mac.words.modify_key_valid_bitmap(|w| {
                w.set_entry_4_valid();
            });
            super::enable_ccmp(
                &mut mac.words,
                Index::constant::<0>(),
                SppAmsdu::Unauthenticated,
            );
            mac.words.order(Fence::All);
        },
    );
}

/// What tells one key from another in an entry's control word: its interface, its kind and its
/// Key ID, three of which carries no flag.
#[test]
fn an_entry_says_whose_key_it_is() {
    let pairwise = MacCcmpKeyIdentity::Pairwise {
        peer: MacAddress::new(PEER),
    };
    let group = |key_id| MacCcmpKeyIdentity::Group {
        address: MacAddress::new([0xff; 6]),
        key_id,
    };
    use MacCryptoInterface::{AccessPoint, Context2, Station};
    for (interface, identity, control) in [
        (Station, pairwise, 0x086c_d5c4),
        (AccessPoint, pairwise, 0x096c_d5c4),
        (Context2, pairwise, 0x0a6c_d5c4),
        (Station, group(U32::constant::<1>()), 0x48cc_ffff),
        (AccessPoint, group(U32::constant::<2>()), 0x89cc_ffff),
        (AccessPoint, group(U32::constant::<3>()), 0xc1cc_ffff),
    ] {
        let [k0, k1, k2, k3] = KEY_WORDS;
        let low = match identity {
            MacCcmpKeyIdentity::Pairwise { .. } => 0xb3a2_9102,
            MacCcmpKeyIdentity::Group { .. } => u32::MAX,
        };
        let at = Index::constant::<2>();
        // A bypassed interface keeps its word.
        same(
            |mac| {
                mac.install_ccmp_entry(interface, at, identity, &KEY, MacInterfaceCipher::Bypass);
            },
            |mac| {
                zeroed(mac, at);
                six(mac, at, [low, control, k0, k1, k2, k3]);
                mac.words.modify_key_valid_bitmap(|w| {
                    w.set_entry_2_valid();
                });
                mac.words.order(Fence::All);
            },
        );
    }
}

/// The three stores of an interface's CCMP: its word, the policy's, and its word again.
fn ccmp(interface: MacCryptoInterface, word: u32) -> [Whole; 3] {
    let own = || match interface {
        MacCryptoInterface::Station => {
            whole!(read_interface_control(Index::constant::<0>()), word)
        }
        MacCryptoInterface::AccessPoint => {
            whole!(read_interface_control(Index::constant::<1>()), word)
        }
        MacCryptoInterface::Context2 => whole!(read_context2_crypto_control(), word),
    };
    [own(), whole!(read_policy_control(), 0xffc0_003f), own()]
}

/// The interface's word is stored whole, the policy's field of sixteen bits cleared, and two bits
/// of the interface's cleared by a change of their own.
#[test]
fn a_cipher_s_words_are_the_vendor_s() {
    use MacCryptoInterface::{AccessPoint, Context2, Station};
    for (interface, spp, word) in [
        (Station, SppAmsdu::Unauthenticated, 0x0003_0103),
        (AccessPoint, SppAmsdu::Authenticated, 0x0003_0303),
        (Context2, SppAmsdu::Authenticated, 0x0003_0303),
    ] {
        stores(
            u32::MAX,
            |mac| mac.configure_ccmp_association(interface, spp),
            ccmp(interface, word),
        );
    }
}

/// A key's installation writes the decision it is given: nothing of it is read back.
#[test]
fn a_key_s_installation_writes_the_decision_it_is_given() {
    for (spp, word) in [
        (SppAmsdu::Unauthenticated, 0x0003_0103),
        (SppAmsdu::Authenticated, 0x0003_0303),
    ] {
        let at = Index::constant::<8>();
        let [k0, k1, k2, k3] = KEY_WORDS;
        let entry = |[low, control, k0, k1, k2, k3]: [u32; 6]| {
            [
                whole!(read_entry_peer_low(at), low),
                whole!(read_entry_peer_control(at), control),
                whole!(read_entry_key_word_0(at), k0),
                whole!(read_entry_key_word_1(at), k1),
                whole!(read_entry_key_word_2(at), k2),
                whole!(read_entry_key_word_3(at), k3),
            ]
        };
        let rest = [
            whole!(read_entry_key_word_4(at), 0),
            whole!(read_entry_key_word_5(at), 0),
            whole!(read_entry_key_word_6(at), 0),
            whole!(read_entry_key_word_7(at), 0),
        ];
        stores(
            u32::MAX,
            |mac| {
                mac.install_ccmp_entry(
                    MacCryptoInterface::AccessPoint,
                    at,
                    MacCcmpKeyIdentity::Pairwise {
                        peer: MacAddress::new(PEER),
                    },
                    &KEY,
                    MacInterfaceCipher::Ccmp(spp),
                );
            },
            entry([0; 6])
                .into_iter()
                .chain(rest)
                .chain(entry([0xb3a2_9102, 0x096c_d5c4, k0, k1, k2, k3]))
                .chain([whole!(read_key_valid_bitmap(), 0x01ff_ffff)])
                .chain(ccmp(MacCryptoInterface::AccessPoint, word)),
        );
    }
}

/// Each interface has its own word, and context two's is another register.
#[test]
fn each_interface_has_its_own_cipher_word() {
    for (interface, position) in [
        (MacCryptoInterface::Station, 0),
        (MacCryptoInterface::AccessPoint, 1),
    ] {
        same(
            |mac| mac.bypass_crypto(interface),
            |mac| {
                super::store_interface_control(
                    &mut mac.words,
                    Index::new(position).unwrap(),
                    super::bypass(U32::constant::<1>()),
                );
                mac.words.order(Fence::All);
            },
        );
        assert_eq!(interface.interface() as usize, position);
        let own = read(0, |mac| {
            mac.bypass_crypto(interface);
            [0, 1].map(|at| {
                mac.words
                    .read_interface_control(Index::new(at).unwrap())
                    .mgmt_rx_crypto_enabled()
            })
        });
        assert_eq!(own, [position == 0, position == 1]);
    }
    let context2 = read(u32::MAX, |mac| {
        mac.bypass_crypto(MacCryptoInterface::Context2);
        let word = mac.words.read_context2_crypto_control();
        (word.bit_16_opaque(), word.bit_17_opaque())
    });
    assert_eq!(context2, (false, false));
    assert_eq!(
        MacCryptoInterface::Context2.interface(),
        Interface::Context2
    );
}

/// The start stores five words whole: over ones nothing is read, and every bit but the two of the
/// management frames' decryption is zero.
#[test]
fn the_cold_bypass_leaves_no_unnamed_bit() {
    stores(
        u32::MAX,
        |mac| mac.initialize_crypto_bypass(),
        [
            whole!(read_interface_control(Index::constant::<0>()), 0x0003_0000),
            whole!(read_interface_control(Index::constant::<1>()), 0x0003_0000),
            whole!(read_context2_crypto_control(), 0),
            whole!(read_word_080c_opaque(), 0),
            whole!(read_policy_control(), 0),
        ],
    );
    same(
        |mac| mac.initialize_crypto_bypass(),
        |mac| {
            for (at, bits) in [
                (0, U32::constant::<1>()),
                (1, U32::constant::<1>()),
                (2, U32::ZERO),
            ] {
                super::store_interface_control(
                    &mut mac.words,
                    Index::new(at).unwrap(),
                    super::bypass(bits),
                );
            }
            use crate::registers::{policy_control, word_080c_opaque};
            mac.words.store_word_080c_opaque(word_080c_opaque::Whole {
                bits_0_31_opaque: 0,
            });
            mac.words.store_policy_control(policy_control::Whole {
                bits_0_5_opaque: U32::ZERO,
                bits_6_21_opaque: 0,
                bits_22_31_opaque: U32::ZERO,
            });
        },
    );
}

/// An entry is invalid before its words are zeroed, and no other loses its bit.
#[test]
fn a_cleared_entry_is_invalid_first() {
    same(
        |mac| mac.clear_ccmp_entry(Index::constant::<24>()),
        |mac| {
            mac.words.modify_key_valid_bitmap(|w| {
                w.clear_entry_24_valid();
            });
            zeroed(mac, Index::constant::<24>());
            mac.words.order(Fence::All);
        },
    );
    for at in MacKeyEntryIndex::every() {
        let valid = read(u32::MAX, |mac| {
            mac.clear_ccmp_entry(at);
            MacKeyEntryIndex::every()
                .filter(|entry| !mac.ccmp_entry_is_valid(*entry))
                .collect::<std::vec::Vec<_>>()
        });
        assert_eq!(valid, [at]);
    }
}

/// Every word of every entry, and nothing of the validity.
#[test]
fn an_erased_table_holds_no_word_of_any_entry() {
    same(
        |mac| mac.erase_key_table(),
        |mac| {
            for at in 0..25 {
                zeroed(mac, Index::new(at).unwrap());
            }
            mac.words.order(Fence::All);
        },
    );
}
