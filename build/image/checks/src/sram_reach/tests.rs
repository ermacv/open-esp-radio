use oer_portable_values_address_space::Address;
use std::collections::BTreeSet;

use super::unreached_sram;
use crate::interrupts::code::Location;

#[test]
fn only_sram_functions_nothing_reaches_are_listed() {
    let functions = [
        (Address::new(0x10), Location::Sram),
        (Address::new(0x20), Location::Sram),
        (Address::new(0x30), Location::Psram),
        (Address::new(0x40), Location::Rom),
    ];
    let reached = BTreeSet::from([Address::new(0x10)]);
    assert_eq!(
        unreached_sram(functions.into_iter(), &reached),
        [Address::new(0x20)]
    );
}
