use std::collections::BTreeSet;

use super::{Cold, outside_sram, unreached_sram};
use crate::interrupts::code::Location;

#[test]
fn a_function_outside_sram_is_named_once_with_the_first_root_reaching_it() {
    let located = |function: u32| match function {
        0x10 | 0x20 => Location::Sram,
        0x30 => Location::Psram,
        _ => Location::Flash,
    };
    let roots = [
        (0x10, BTreeSet::from([0x10, 0x30])),
        (0x20, BTreeSet::from([0x20, 0x30, 0x40])),
    ];
    let found = outside_sram(&roots, located, |root, function| vec![root, function]);
    assert_eq!(
        found,
        [
            Cold {
                function: 0x30,
                location: Location::Psram,
                root: 0x10,
                chain: vec![0x10, 0x30],
            },
            Cold {
                function: 0x40,
                location: Location::Flash,
                root: 0x20,
                chain: vec![0x20, 0x40],
            },
        ]
    );
}

#[test]
fn only_sram_functions_nothing_reaches_are_listed() {
    let functions = [
        (0x10, Location::Sram),
        (0x20, Location::Sram),
        (0x30, Location::Psram),
        (0x40, Location::Rom),
    ];
    let reached = BTreeSet::from([0x10]);
    assert_eq!(unreached_sram(functions.into_iter(), &reached), [0x20]);
}
