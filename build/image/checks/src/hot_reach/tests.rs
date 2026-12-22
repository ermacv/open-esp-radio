use oer_portable_values_address_space::{Address, Image as Space};
use std::collections::BTreeSet;

use super::{Cold, outside_sram, unreached_sram};
use crate::interrupts::code::Location;

#[test]
fn a_function_outside_sram_is_named_once_with_the_first_root_reaching_it() {
    let located = |function: Address<Space>| match function.get() {
        0x10 | 0x20 => Location::Sram,
        0x30 => Location::Psram,
        _ => Location::Flash,
    };
    let roots = [
        (
            Address::new(0x10),
            BTreeSet::from([0x10, 0x30].map(Address::new)),
        ),
        (
            Address::new(0x20),
            BTreeSet::from([0x20, 0x30, 0x40].map(Address::new)),
        ),
    ];
    let found = outside_sram(&roots, located, |root, function| vec![root, function]);
    assert_eq!(
        found,
        [
            Cold {
                function: Address::new(0x30),
                location: Location::Psram,
                root: Address::new(0x10),
                chain: vec![Address::new(0x10), Address::new(0x30)],
            },
            Cold {
                function: Address::new(0x40),
                location: Location::Flash,
                root: Address::new(0x20),
                chain: vec![Address::new(0x20), Address::new(0x40)],
            },
        ]
    );
}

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
