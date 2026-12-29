//! The publication of an interface's receive address.

use crate::MacAddress;
use oer_portable_values_bounded::{Index, bits::U32};

use crate::mac::tests::{same, stores, whole};
use crate::registers::{
    address_high::{self, RxPolicyEnable},
    address_low,
    dictionaries::Interface,
};
use std::boxed::Box;

#[test]
fn an_address_goes_low_then_high_from_zero_and_is_matched_last() {
    for (interface, index) in [
        (Interface::Station, Index::constant::<0>()),
        (Interface::AccessPoint, Index::constant::<1>()),
        (Interface::Context2, Index::constant::<2>()),
        (Interface::Context3, Index::constant::<3>()),
    ] {
        same(
            |mac| {
                mac.publish_address(
                    interface,
                    MacAddress::new([0x02, 0x11, 0x22, 0x33, 0x44, 0x55]),
                )
            },
            |mac| {
                // Neither word is read, and nothing of it is kept.
                mac.words.store_address_low(
                    index,
                    address_low::Whole {
                        bytes_0_3: 0x3322_1102,
                    },
                );
                mac.words.store_address_high(
                    index,
                    address_high::Whole {
                        bytes_4_5: 0x5544,
                        rx_policy_enable: RxPolicyEnable::Disabled,
                        bits_17_31_opaque: U32::ZERO,
                    },
                );
                mac.words.modify_address_high(index, |w| {
                    w.set_rx_policy_enable(RxPolicyEnable::Enabled);
                });
            },
        );
    }
}

#[test]
fn an_address_leaves_nothing_of_what_the_words_held() {
    let at = Index::constant::<0>();
    stores(
        u32::MAX,
        |mac| {
            mac.publish_address(
                Interface::Station,
                MacAddress::new([0x02, 0x11, 0x22, 0x33, 0x44, 0x55]),
            );
        },
        [
            whole!(read_address_low(at), 0x3322_1102),
            whole!(read_address_high(at), 0x0000_5544),
            whole!(read_address_high(at), 0x0001_5544),
        ],
    );
}
