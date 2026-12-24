//! The publication of an interface's receive address.

use oer_portable_values_bounded::{Index, bits::U32};

use crate::mac::tests::same;
use crate::registers::{address_high::RxPolicyEnable, dictionaries::Interface};

#[test]
fn an_address_goes_low_then_high_from_zero_and_is_matched_last() {
    for (interface, index) in [
        (Interface::Station, Index::constant::<0>()),
        (Interface::AccessPoint, Index::constant::<1>()),
        (Interface::Context2, Index::constant::<2>()),
        (Interface::Context3, Index::constant::<3>()),
    ] {
        same(
            |mac| mac.publish_address(interface, [0x02, 0x11, 0x22, 0x33, 0x44, 0x55]),
            |mac| {
                let block = &mut mac.interface_address;
                block.modify_address_low(index, |w| {
                    w.set_bytes_0_3(0x3322_1102);
                });
                // The high word is stored whole: nothing it read is kept.
                block.modify_address_high(index, |w| {
                    w.set_bytes_4_5(0x5544)
                        .set_rx_policy_enable(RxPolicyEnable::Disabled)
                        .set_bits_17_31_opaque(U32::constant::<0>());
                });
                block.modify_address_high(index, |w| {
                    w.set_rx_policy_enable(RxPolicyEnable::Enabled);
                });
            },
        );
    }
}
